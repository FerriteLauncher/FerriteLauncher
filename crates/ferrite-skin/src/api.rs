//! The Minecraft services calls behind the profile page of minecraft.net:
//! read the player's skin and capes, upload or reset the skin, choose or
//! hide the cape. Every call needs the account's Minecraft access token.

use ferrite_net::{Body, Client, JsonResponse, NetError, Request};
use serde::Deserialize;
use serde_json::Value;

use crate::texture::{MAX_FILE_BYTES, SkinModel};

/// Base address of Minecraft services.
pub const SERVICES_URL: &str = "https://api.minecraftservices.com";

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("Minecraft services did not accept the account's sign-in; sign in again")]
    Unauthorized,
    #[error("this account does not own Minecraft: Java Edition, so it has no profile")]
    NoProfile,
    #[error("Minecraft services allow only a few changes in a short time; try again in a minute")]
    RateLimited,
    #[error("Minecraft services refused the change: {0}")]
    Refused(String),
    #[error("Minecraft services answered HTTP {status}: {detail}")]
    Http { status: u16, detail: String },
    #[error("unexpected answer from Minecraft services: {0}")]
    Malformed(String),
    #[error("the {what} picture is larger than {MAX_FILE_BYTES} bytes")]
    TooLarge { what: &'static str },
}

/// Whether a skin or cape is the one in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum State {
    Active,
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Skin {
    pub id: String,
    pub state: State,
    pub url: String,
    #[serde(default, rename = "variant")]
    variant: Option<String>,
    /// Set for the game's own skins, for example `STEVE`.
    #[serde(default)]
    pub alias: Option<String>,
}

impl Skin {
    pub fn model(&self) -> SkinModel {
        self.variant
            .as_deref()
            .and_then(SkinModel::parse)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Cape {
    pub id: String,
    pub state: State,
    pub url: String,
    /// The cape's name, for example `Migrator`.
    #[serde(default)]
    pub alias: Option<String>,
}

impl Cape {
    /// The name to show.
    pub fn name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.id)
    }
}

/// The player's profile with their skins and capes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<Skin>,
    #[serde(default)]
    pub capes: Vec<Cape>,
}

impl Profile {
    /// The skin in use.
    pub fn active_skin(&self) -> Option<&Skin> {
        self.skins
            .iter()
            .find(|s| s.state == State::Active)
            .or_else(|| self.skins.first())
    }

    /// The cape shown, if any.
    pub fn active_cape(&self) -> Option<&Cape> {
        self.capes.iter().find(|c| c.state == State::Active)
    }
}

/// Client of the profile calls.
pub struct ProfileApi {
    client: Client,
    base: String,
}

impl ProfileApi {
    /// `base` is [`SERVICES_URL`] or a replacement (mirror, test server).
    pub fn new(client: Client, base: &str) -> Self {
        Self {
            client,
            base: base.trim_end_matches('/').to_owned(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// The profile with its skins and capes.
    pub fn profile(&self, token: &str) -> Result<Profile, ApiError> {
        let r = self.client.send_json(authorized(
            Request::get(self.url("/minecraft/profile")),
            token,
        ))?;
        parse_profile(r)
    }

    /// Upload `png` as the skin, drawn with `model`'s arms.
    pub fn upload_skin(
        &self,
        token: &str,
        model: SkinModel,
        png: &[u8],
    ) -> Result<Profile, ApiError> {
        if png.len() > MAX_FILE_BYTES {
            return Err(ApiError::TooLarge { what: "skin" });
        }
        let (content_type, bytes) = multipart(model.api_name(), png);
        let r = self.client.send_json(authorized(
            Request::post(
                self.url("/minecraft/profile/skins"),
                Body::Raw {
                    content_type,
                    bytes,
                },
            ),
            token,
        ))?;
        self.changed(r, token)
    }

    /// Go back to the default skin.
    pub fn reset_skin(&self, token: &str) -> Result<Profile, ApiError> {
        let r = self.client.send_json(authorized(
            Request::delete(self.url("/minecraft/profile/skins/active")),
            token,
        ))?;
        self.changed(r, token)
    }

    /// Show the owned cape `cape_id`.
    pub fn show_cape(&self, token: &str, cape_id: &str) -> Result<Profile, ApiError> {
        let body =
            serde_json::to_vec(&serde_json::json!({ "capeId": cape_id })).expect("serializable");
        let r = self.client.send_json(authorized(
            Request::put(
                self.url("/minecraft/profile/capes/active"),
                Body::Json(body),
            ),
            token,
        ))?;
        self.changed(r, token)
    }

    /// Show no cape.
    pub fn hide_cape(&self, token: &str) -> Result<Profile, ApiError> {
        let r = self.client.send_json(authorized(
            Request::delete(self.url("/minecraft/profile/capes/active")),
            token,
        ))?;
        self.changed(r, token)
    }

    /// The profile after a change: the answer usually is the profile; if
    /// it is something else, ask again.
    fn changed(&self, r: JsonResponse, token: &str) -> Result<Profile, ApiError> {
        check(&r)?;
        match serde_json::from_value::<Profile>(r.value) {
            Ok(p) => Ok(p),
            Err(_) => self.profile(token),
        }
    }

    /// Download a skin or cape picture from the address the profile gave.
    pub fn texture(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let url = secure_texture_url(url);
        let mut body = self.client.open(&url)?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut std::io::Read::take(&mut body, MAX_FILE_BYTES as u64 + 1),
            &mut bytes,
        )
        .map_err(|source| NetError::Read {
            url: url.clone(),
            source,
        })?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ApiError::TooLarge { what: "downloaded" });
        }
        Ok(bytes)
    }
}

/// Minecraft services give texture addresses as `http://textures.minecraft.net/...`;
/// the same files are served over HTTPS.
pub fn secure_texture_url(url: &str) -> String {
    match url.strip_prefix("http://textures.minecraft.net/") {
        Some(rest) => format!("https://textures.minecraft.net/{rest}"),
        None => url.to_owned(),
    }
}

fn authorized(r: Request, token: &str) -> Request {
    r.header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
}

fn check(r: &JsonResponse) -> Result<(), ApiError> {
    if r.is_success() {
        return Ok(());
    }
    let message = ["errorMessage", "error_description", "error"]
        .iter()
        .find_map(|k| r.value.get(*k).and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| match &r.value {
            Value::Null => String::new(),
            Value::String(s) => s.chars().take(200).collect(),
            v => v.to_string(),
        });
    Err(match r.status {
        401 => ApiError::Unauthorized,
        404 => ApiError::NoProfile,
        429 => ApiError::RateLimited,
        400 if !message.is_empty() => ApiError::Refused(message),
        status => ApiError::Http {
            status,
            detail: message,
        },
    })
}

fn parse_profile(r: JsonResponse) -> Result<Profile, ApiError> {
    check(&r)?;
    serde_json::from_value(r.value).map_err(|e| ApiError::Malformed(e.to_string()))
}

/// A `multipart/form-data` body with the `variant` field and the picture
/// as the `file` field.
fn multipart(variant: &str, png: &[u8]) -> (String, Vec<u8>) {
    // The boundary must not occur in the picture; a PNG's bytes are
    // arbitrary, so pick one that does not.
    let mut n: u64 = 0x5eed_f00d;
    let boundary = loop {
        let b = format!("----ferrite-skin-{n:016x}");
        if !png.windows(b.len()).any(|w| w == b.as_bytes()) {
            break b;
        }
        n = n.wrapping_mul(6364136223846793005).wrapping_add(1);
    };
    let mut body = Vec::with_capacity(png.len() + 400);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\
             Content-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::Method;
    use ferrite_net::memory::MemoryTransport;

    use super::*;

    const BASE: &str = "https://services.test";

    fn api() -> (Arc<MemoryTransport>, ProfileApi) {
        let t = Arc::new(MemoryTransport::new());
        (
            t.clone(),
            ProfileApi::new(Client::new(t), "https://services.test/"),
        )
    }

    fn profile_json(cape_active: bool) -> Vec<u8> {
        format!(
            r#"{{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch",
            "skins":[{{"id":"s1","state":"ACTIVE","url":"http://textures.minecraft.net/texture/abc",
            "textureKey":"abc","variant":"SLIM"}}],
            "capes":[{{"id":"c1","state":"{}","url":"http://textures.minecraft.net/texture/cape1","alias":"Migrator"}},
            {{"id":"c2","state":"INACTIVE","url":"http://textures.minecraft.net/texture/cape2"}}],
            "profileActions":{{}}}}"#,
            if cape_active { "ACTIVE" } else { "INACTIVE" }
        )
        .into_bytes()
    }

    #[test]
    fn reads_the_profile() {
        let (t, api) = api();
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile_json(true),
        );
        let p = api.profile("tok").unwrap();
        assert_eq!(p.name, "Notch");
        let skin = p.active_skin().unwrap();
        assert_eq!(skin.model(), SkinModel::Slim);
        assert_eq!(p.active_cape().unwrap().name(), "Migrator");
        assert_eq!(p.capes[1].name(), "c2");
        let req = &t.requests()[0];
        assert!(
            req.headers
                .contains(&("Authorization".into(), "Bearer tok".into()))
        );
    }

    #[test]
    fn uploads_a_skin_as_multipart() {
        let (t, api) = api();
        t.route(
            &format!("{BASE}/minecraft/profile/skins"),
            200,
            profile_json(false),
        );
        let png = b"\x89PNG fake picture bytes";
        api.upload_skin("tok", SkinModel::Classic, png).unwrap();
        let req = &t.requests()[0];
        assert_eq!(req.method, Method::Post);
        let Body::Raw {
            content_type,
            bytes,
        } = &req.body
        else {
            panic!("{:?}", req.body)
        };
        let boundary = content_type
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        let text = String::from_utf8_lossy(bytes);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"variant\"\r\n\r\nclassic\r\n"));
        assert!(text.contains("name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n\u{fffd}PNG fake picture bytes\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn cape_calls_and_reread_after_an_empty_answer() {
        let (t, api) = api();
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            200,
            b"".to_vec(),
        );
        t.route(
            &format!("{BASE}/minecraft/profile"),
            200,
            profile_json(true),
        );
        let p = api.show_cape("tok", "c1").unwrap();
        assert_eq!(p.active_cape().unwrap().id, "c1");
        let reqs = t.requests();
        assert_eq!(reqs[0].method, Method::Put);
        let Body::Json(b) = &reqs[0].body else {
            panic!()
        };
        assert_eq!(
            serde_json::from_slice::<Value>(b).unwrap(),
            serde_json::json!({"capeId": "c1"})
        );
        assert_eq!(reqs[1].method, Method::Get);
        api.hide_cape("tok").unwrap();
        assert_eq!(t.requests()[2].method, Method::Delete);
    }

    #[test]
    fn maps_errors() {
        let (t, api) = api();
        let url = format!("{BASE}/minecraft/profile");
        t.route(&url, 401, b"".to_vec());
        assert!(matches!(api.profile("t"), Err(ApiError::Unauthorized)));
        t.route(&url, 429, b"".to_vec());
        assert!(matches!(api.profile("t"), Err(ApiError::RateLimited)));
        t.route(
            &format!("{BASE}/minecraft/profile/capes/active"),
            400,
            br#"{"path":"/minecraft/profile/capes/active","errorMessage":"profile does not own cape"}"#
                .to_vec(),
        );
        match api.show_cape("t", "x") {
            Err(ApiError::Refused(m)) => assert_eq!(m, "profile does not own cape"),
            other => panic!("{other:?}"),
        }
        t.route(&url, 500, b"<html>oops</html>".to_vec());
        assert!(matches!(
            api.profile("t"),
            Err(ApiError::Http { status: 500, .. })
        ));
    }

    #[test]
    fn textures_over_https_and_limited() {
        assert_eq!(
            secure_texture_url("http://textures.minecraft.net/texture/abc"),
            "https://textures.minecraft.net/texture/abc"
        );
        assert_eq!(
            secure_texture_url("http://127.0.0.1/t"),
            "http://127.0.0.1/t"
        );
        let (t, api) = api();
        t.route(
            "https://textures.minecraft.net/texture/abc",
            200,
            b"png".to_vec(),
        );
        assert_eq!(
            api.texture("http://textures.minecraft.net/texture/abc")
                .unwrap(),
            b"png"
        );
        t.route("https://x.test/big", 200, vec![0; MAX_FILE_BYTES + 1]);
        assert!(matches!(
            api.texture("https://x.test/big"),
            Err(ApiError::TooLarge { .. })
        ));
    }
}
