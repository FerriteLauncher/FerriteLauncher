import json,sys,time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
port=int(sys.argv[1]); B=f"http://127.0.0.1:{port}"; t0=time.time()
def e(**u): return {"endpoints":{k:{"uri":v} for k,v in u.items()}}
D={"environment":"prod","product":"minecraft","discovery":{"product":"minecraft","authentication":e(getPublicKeys=B+"/publickeys"),
 "session":e(join=B+"/session/minecraft/join",verify=B+"/session/minecraft/hasJoined",getProfileById=B+"/session/minecraft/profile/{profileId}"),
 "player":e(getAttributes=B+"/player/attributes",updateAttributes=B+"/player/attributes",getCertificates=B+"/player/certificates",getBlocklist=B+"/privacy/blocklist",getFriends=B+"/friends",updateFriends=B+"/friends",updatePresence=B+"/presence",sendReport=B+"/player/report"),
 "profiles":e(getManyByName=B+"/profiles/minecraft",getByName=B+"/users/profiles/minecraft/{name}"),"telemetry":e(sendEvents=B+"/events"),"signaling":e()}}
ON={"enabled":True}
A={"privileges":{k:ON for k in("onlineChat","multiplayerServer","multiplayerRealms","telemetry","optionalTelemetry")},"profanityFilterPreferences":{"profanityFilterOn":False},"banStatus":{"bannedScopes":{}}}
class H(BaseHTTPRequestHandler):
    protocol_version="HTTP/1.1"
    def any(self):
        self.rfile.read(int(self.headers.get("content-length") or 0)); p=self.path.split("?")[0]
        for x in("/services","/session/session"):
            if p.startswith(x): p=p[len(x):] if x=="/services" else p[8:]
        sys.stdout.reconfigure(line_buffering=True); print(f"{time.time()-t0:6.1f} {self.command} {self.path[:80]}",flush=True)
        b={"/minecraft/client":D,"/player/attributes":A,"/privileges":A,"/publickeys":{"profilePropertyKeys":[],"playerCertificateKeys":[]},"/privacy/blocklist":{"blockedProfiles":[]},"/friends":{"friends":[],"incomingRequests":[],"outgoingRequests":[]}}.get(p,{})
        if "/session/minecraft/profile/" in p: b={"id":p.split("/")[-1],"name":"Alex","properties":[]}
        b=json.dumps(b).encode(); self.send_response(200); self.send_header("Content-Type","application/json"); self.send_header("Content-Length",str(len(b))); self.end_headers(); self.wfile.write(b)
    do_GET=do_POST=do_PUT=do_DELETE=any
    def log_message(self,*a): pass
ThreadingHTTPServer(("127.0.0.1",port),H).serve_forever()
