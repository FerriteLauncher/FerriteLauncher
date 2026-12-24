//! Microsoft account sign-in for Minecraft: Java Edition.
//!
//! The chain is:
//! 1. OAuth 2.0 device code flow against Microsoft identity
//!    (`XboxLive.signin offline_access`). The player opens a URL and
//!    enters a code; the launcher polls until they finish.
//! 2. Xbox Live user authentication with the Microsoft access token.
//! 3. XSTS authorization for `rp://api.minecraftservices.com/`.
//! 4. `login_with_xbox` on Minecraft services, which returns the game
//!    access token.
//! 5. The Minecraft profile (name and UUID). A 404 means the account does
//!    not own the game.
//!
//! An Azure application (client) id is required. Mojang only lets
//! applications it has approved call the Minecraft services API, so the
//! id must be one that has been granted that access.

use std::time::Duration;

use base64::Engine;
use ferrite_net::{Body, Client, JsonResponse, NetError, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{Session, UserType, now_unix};

pub const DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
pub const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
pub const XBL_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
pub const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
/// Base address of Minecraft services.
pub const SERVICES_URL: &str = "https://api.minecraftservices.com";
pub const MC_LOGIN_PATH: &str = "/authentication/login_with_xbox";
pub const MC_PROFILE_PATH: &str = "/minecraft/profile";
pub const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
pub const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
pub const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("{step} failed with HTTP {status}: {detail}")]
    Http {
        step: &'static str,
        status: u16,
        detail: String,
    },
    #[error("unexpected response from {step}: missing {field}")]
    Malformed {
        step: &'static str,
        field: &'static str,
    },
    #[error("the sign-in code expired before it was used")]
    Expired,
    #[error("sign-in was declined")]
    Declined,
    #[error("this Microsoft account has no Xbox profile; create one at xbox.com first")]
    NoXboxAccount,
    #[error("Xbox Live is not available in this account's country or region")]
    XboxRegionBlocked,
    #[error("this is a child account; an adult must add it to a Microsoft family first")]
    ChildAccount,
    #[error("Xbox Live denied access (XErr {0})")]
    Xsts(u64),
    #[error("this account does not own Minecraft: Java Edition")]
    NotOwned,
    #[error(
        "Minecraft services rejected this application (client id {0}); an id of your own must first be approved for the Minecraft API"
    )]
    AppNotApproved(String),
}

/// Information to show to the player during device code sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceCode {
    pub user_code: String,
    pub device_code: String,
    pub verification_uri: String,
    /// Seconds until the code expires.
    pub expires_in: u64,
    /// Seconds between polls.
    #[serde(default = "default_interval")]
    pub interval: u64,
    /// Ready-made instruction text from Microsoft.
    #[serde(default)]
    pub message: String,
}

fn default_interval() -> u64 {
    5
}

/// Tokens from the Microsoft identity platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MsaToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: u64,
}

/// Result of a complete sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicrosoftLogin {
    pub session: Session,
    /// Store this to sign in again later without the device code step.
    pub refresh_token: Option<String>,
    /// Address of the Minecraft services that returned the account's
    /// profile, which they do only for accounts that own the game:
    /// [`SERVICES_URL`], unless [`MicrosoftAuth::with_services_url`]
    /// replaced it.
    pub ownership_service: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollState {
    Pending,
    SlowDown,
}

pub struct MicrosoftAuth {
    client: Client,
    client_id: String,
    services_url: String,
}

impl MicrosoftAuth {
    pub fn new(client: Client, client_id: impl Into<String>) -> Self {
        Self {
            client,
            client_id: client_id.into(),
            services_url: SERVICES_URL.to_owned(),
        }
    }

    /// Talk to Minecraft services at `base` instead of [`SERVICES_URL`]
    /// (a mirror or a test server). Microsoft and Xbox Live are not
    /// replaced.
    pub fn with_services_url(mut self, base: &str) -> Self {
        self.services_url = base.trim_end_matches('/').to_owned();
        self
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// Step 1a: request a device code to show to the player.
    pub fn start_device_code(&self) -> Result<DeviceCode, AuthError> {
        let r = self.client.send_json(Request::post(
            DEVICE_CODE_URL,
            Body::Form(vec![
                ("client_id".into(), self.client_id.clone()),
                ("scope".into(), SCOPE.into()),
            ]),
        ))?;
        let value = expect_ok("device code request", r)?;
        serde_json::from_value(value).map_err(|_| AuthError::Malformed {
            step: "device code request",
            field: "device_code",
        })
    }

    /// Step 1b: poll the token endpoint once.
    pub fn poll_once(&self, code: &DeviceCode) -> Result<Result<MsaToken, PollState>, AuthError> {
        let r = self.client.send_json(Request::post(
            TOKEN_URL,
            Body::Form(vec![
                (
                    "grant_type".into(),
                    "urn:ietf:params:oauth:grant-type:device_code".into(),
                ),
                ("client_id".into(), self.client_id.clone()),
                ("device_code".into(), code.device_code.clone()),
            ]),
        ))?;
        if r.is_success() {
            return parse_msa_token(r.value).map(Ok);
        }
        match r.value.get("error").and_then(Value::as_str) {
            Some("authorization_pending") => Ok(Err(PollState::Pending)),
            Some("slow_down") => Ok(Err(PollState::SlowDown)),
            Some("expired_token") | Some("code_expired") => Err(AuthError::Expired),
            Some("authorization_declined") | Some("access_denied") => Err(AuthError::Declined),
            _ => Err(http_error("token polling", &r)),
        }
    }

    /// Step 1b: poll until the player completes sign-in or the code expires.
    pub fn poll_until_done(&self, code: &DeviceCode) -> Result<MsaToken, AuthError> {
        let mut interval = code.interval.max(1);
        let deadline = now_unix() + code.expires_in;
        loop {
            std::thread::sleep(Duration::from_secs(interval));
            match self.poll_once(code)? {
                Ok(token) => return Ok(token),
                Err(PollState::Pending) => {}
                Err(PollState::SlowDown) => interval += 5,
            }
            if now_unix() >= deadline {
                return Err(AuthError::Expired);
            }
        }
    }

    /// Get a fresh Microsoft token from a stored refresh token.
    pub fn refresh(&self, refresh_token: &str) -> Result<MsaToken, AuthError> {
        let r = self.client.send_json(Request::post(
            TOKEN_URL,
            Body::Form(vec![
                ("grant_type".into(), "refresh_token".into()),
                ("client_id".into(), self.client_id.clone()),
                ("refresh_token".into(), refresh_token.into()),
                ("scope".into(), SCOPE.into()),
            ]),
        ))?;
        parse_msa_token(expect_ok("token refresh", r)?)
    }

    /// Steps 2 to 5: exchange a Microsoft token for a game session.
    pub fn login_minecraft(&self, msa: &MsaToken) -> Result<MicrosoftLogin, AuthError> {
        // 2. Xbox Live user token.
        let xbl = self.post_json(
            "Xbox Live authentication",
            XBL_URL,
            json!({
                "Properties": {
                    "AuthMethod": "RPS",
                    "SiteName": "user.auth.xboxlive.com",
                    "RpsTicket": format!("d={}", msa.access_token),
                },
                "RelyingParty": "http://auth.xboxlive.com",
                "TokenType": "JWT",
            }),
        )?;
        let xbl = expect_ok("Xbox Live authentication", xbl)?;
        let xbl_token = str_field(&xbl, "Token", "Xbox Live authentication")?;

        // 3. XSTS token for Minecraft services.
        let xsts = self.post_json(
            "XSTS authorization",
            XSTS_URL,
            json!({
                "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
                "RelyingParty": "rp://api.minecraftservices.com/",
                "TokenType": "JWT",
            }),
        )?;
        if xsts.status == 401 {
            let code = xsts.value.get("XErr").and_then(Value::as_u64).unwrap_or(0);
            return Err(match code {
                2148916233 => AuthError::NoXboxAccount,
                2148916235 => AuthError::XboxRegionBlocked,
                2148916236..=2148916238 => AuthError::ChildAccount,
                other => AuthError::Xsts(other),
            });
        }
        let xsts = expect_ok("XSTS authorization", xsts)?;
        let xsts_token = str_field(&xsts, "Token", "XSTS authorization")?;
        let uhs = xsts
            .pointer("/DisplayClaims/xui/0/uhs")
            .and_then(Value::as_str)
            .ok_or(AuthError::Malformed {
                step: "XSTS authorization",
                field: "DisplayClaims.xui[0].uhs",
            })?;

        // 4. Minecraft access token.
        let mc = self.post_json(
            "Minecraft login",
            &format!("{}{MC_LOGIN_PATH}", self.services_url),
            json!({ "identityToken": format!("XBL3.0 x={uhs};{xsts_token}") }),
        )?;
        if mc.status == 403 {
            return Err(AuthError::AppNotApproved(self.client_id.clone()));
        }
        let mc = expect_ok("Minecraft login", mc)?;
        let access_token = str_field(&mc, "access_token", "Minecraft login")?.to_owned();
        let expires_in = mc
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(86_400);

        // 5. Profile.
        let profile = self.client.send_json(
            Request::get(format!("{}{MC_PROFILE_PATH}", self.services_url))
                .header("Authorization", format!("Bearer {access_token}")),
        )?;
        if profile.status == 404 {
            return Err(AuthError::NotOwned);
        }
        let profile = expect_ok("profile request", profile)?;
        let name = str_field(&profile, "name", "profile request")?.to_owned();
        let uuid = str_field(&profile, "id", "profile request")?.replace('-', "");

        Ok(MicrosoftLogin {
            session: Session {
                name,
                uuid,
                xuid: jwt_claim(&access_token, "xuid"),
                access_token,
                user_type: UserType::Msa,
                expires_at: Some(now_unix() + expires_in),
            },
            refresh_token: msa.refresh_token.clone(),
            ownership_service: self.services_url.clone(),
        })
    }

    /// Sign in again from a stored refresh token.
    pub fn login_with_refresh_token(
        &self,
        refresh_token: &str,
    ) -> Result<MicrosoftLogin, AuthError> {
        let msa = self.refresh(refresh_token)?;
        let mut login = self.login_minecraft(&msa)?;
        // Microsoft may or may not rotate the refresh token.
        if login.refresh_token.is_none() {
            login.refresh_token = Some(refresh_token.to_owned());
        }
        Ok(login)
    }

    fn post_json(
        &self,
        _step: &'static str,
        url: &str,
        body: Value,
    ) -> Result<JsonResponse, AuthError> {
        Ok(self.client.send_json(
            Request::post(
                url,
                Body::Json(serde_json::to_vec(&body).expect("serializable")),
            )
            .header("Accept", "application/json"),
        )?)
    }
}

fn expect_ok(step: &'static str, r: JsonResponse) -> Result<Value, AuthError> {
    if r.is_success() {
        Ok(r.value)
    } else {
        Err(http_error(step, &r))
    }
}

fn http_error(step: &'static str, r: &JsonResponse) -> AuthError {
    let detail = r
        .value
        .get("error_description")
        .or_else(|| r.value.get("errorMessage"))
        .or_else(|| r.value.get("error"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| r.value.to_string());
    AuthError::Http {
        step,
        status: r.status,
        detail,
    }
}

fn str_field<'a>(
    v: &'a Value,
    field: &'static str,
    step: &'static str,
) -> Result<&'a str, AuthError> {
    v.get(field)
        .and_then(Value::as_str)
        .ok_or(AuthError::Malformed { step, field })
}

fn parse_msa_token(v: Value) -> Result<MsaToken, AuthError> {
    Ok(MsaToken {
        access_token: str_field(&v, "access_token", "token request")?.to_owned(),
        refresh_token: v
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_owned),
        expires_in: v.get("expires_in").and_then(Value::as_u64).unwrap_or(3600),
    })
}

/// Read a string or number claim from a JWT payload without verifying it.
fn jwt_claim(token: &str, claim: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    match v.get(claim)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    fn auth() -> (Arc<MemoryTransport>, MicrosoftAuth) {
        let t = Arc::new(MemoryTransport::new());
        (t.clone(), MicrosoftAuth::new(Client::new(t), "client-id"))
    }

    fn mc_token() -> String {
        let payload =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"xuid":"2535"}"#);
        format!("h.{payload}.s")
    }

    fn route_xbox_chain(t: &MemoryTransport) {
        t.route(
            XBL_URL,
            200,
            br#"{"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#.to_vec(),
        );
        t.route(
            XSTS_URL,
            200,
            br#"{"Token":"xsts","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#.to_vec(),
        );
        t.route(
            MC_LOGIN_URL,
            200,
            format!(r#"{{"access_token":"{}","expires_in":86400}}"#, mc_token()).into_bytes(),
        );
        t.route(
            MC_PROFILE_URL,
            200,
            br#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#.to_vec(),
        );
    }

    #[test]
    fn device_code_then_full_chain() {
        let (t, a) = auth();
        t.route(
            DEVICE_CODE_URL,
            200,
            br#"{"user_code":"ABCD","device_code":"dc","verification_uri":"https://microsoft.com/link","expires_in":900,"interval":5}"#.to_vec(),
        );
        t.route_sequence(
            TOKEN_URL,
            vec![
                (400, br#"{"error":"authorization_pending"}"#.to_vec()),
                (400, br#"{"error":"slow_down"}"#.to_vec()),
                (
                    200,
                    br#"{"access_token":"msa","refresh_token":"rt","expires_in":3600}"#.to_vec(),
                ),
            ],
        );
        route_xbox_chain(&t);

        let code = a.start_device_code().unwrap();
        assert_eq!(code.user_code, "ABCD");
        assert_eq!(a.poll_once(&code).unwrap(), Err(PollState::Pending));
        assert_eq!(a.poll_once(&code).unwrap(), Err(PollState::SlowDown));
        let msa = a.poll_once(&code).unwrap().unwrap();
        let login = a.login_minecraft(&msa).unwrap();
        assert_eq!(login.session.name, "Notch");
        assert_eq!(login.session.uuid, "069a79f444e94726a5befca90e38aaf5");
        assert_eq!(login.session.user_type, UserType::Msa);
        assert_eq!(login.session.xuid.as_deref(), Some("2535"));
        assert_eq!(login.refresh_token.as_deref(), Some("rt"));
        assert_eq!(login.ownership_service, SERVICES_URL);

        // The XBL request carries the Microsoft token as an RPS ticket.
        let xbl = t.requests().into_iter().find(|r| r.url == XBL_URL).unwrap();
        let Body::Json(body) = xbl.body else { panic!() };
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["Properties"]["RpsTicket"], "d=msa");
    }

    #[test]
    fn maps_errors() {
        let (t, a) = auth();
        let msa = MsaToken {
            access_token: "m".into(),
            refresh_token: None,
            expires_in: 1,
        };
        t.route(
            XBL_URL,
            200,
            br#"{"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#.to_vec(),
        );
        t.route(XSTS_URL, 401, br#"{"XErr":2148916238}"#.to_vec());
        assert!(matches!(
            a.login_minecraft(&msa),
            Err(AuthError::ChildAccount)
        ));

        route_xbox_chain(&t);
        t.route(MC_PROFILE_URL, 404, b"{}".to_vec());
        assert!(matches!(a.login_minecraft(&msa), Err(AuthError::NotOwned)));

        // An application Mojang has not approved.
        t.route(MC_LOGIN_URL, 403, b"{}".to_vec());
        let e = a.login_minecraft(&msa).unwrap_err();
        assert!(matches!(e, AuthError::AppNotApproved(_)));
        assert!(e.to_string().contains("client id client-id"), "{e}");

        t.route(TOKEN_URL, 400, br#"{"error":"expired_token"}"#.to_vec());
        let code = DeviceCode {
            user_code: "u".into(),
            device_code: "d".into(),
            verification_uri: "v".into(),
            expires_in: 1,
            interval: 1,
            message: String::new(),
        };
        assert!(matches!(a.poll_once(&code), Err(AuthError::Expired)));
    }

    #[test]
    fn services_url_can_be_replaced() {
        let t = Arc::new(MemoryTransport::new());
        let a = MicrosoftAuth::new(Client::new(t.clone()), "c")
            .with_services_url("http://127.0.0.1:9/");
        route_xbox_chain(&t);
        t.route(
            "http://127.0.0.1:9/authentication/login_with_xbox",
            200,
            format!(r#"{{"access_token":"{}"}}"#, mc_token()).into_bytes(),
        );
        t.route(
            "http://127.0.0.1:9/minecraft/profile",
            200,
            br#"{"id":"u","name":"Local"}"#.to_vec(),
        );
        let msa = MsaToken {
            access_token: "m".into(),
            refresh_token: None,
            expires_in: 1,
        };
        let login = a.login_minecraft(&msa).unwrap();
        assert_eq!(login.session.name, "Local");
        assert_eq!(login.ownership_service, "http://127.0.0.1:9");
        assert_eq!(t.request_count(MC_PROFILE_URL), 0);
    }

    #[test]
    fn refresh_keeps_old_token_if_not_rotated() {
        let (t, a) = auth();
        t.route(
            TOKEN_URL,
            200,
            br#"{"access_token":"msa","expires_in":3600}"#.to_vec(),
        );
        route_xbox_chain(&t);
        let login = a.login_with_refresh_token("old").unwrap();
        assert_eq!(login.refresh_token.as_deref(), Some("old"));
    }
}
