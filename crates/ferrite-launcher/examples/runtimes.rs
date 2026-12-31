//! TEMPORARY: installs Mojang's Java runtimes and prints their folders.
use ferrite_java::jre::{RUNTIME_INDEX_URL, RuntimeProvisioner};
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, Downloader};
fn main() {
    let root = std::env::args().nth(1).unwrap();
    let client = Client::default_with_user_agent("FerriteLauncher-probe");
    let p = RuntimeProvisioner::new(client.clone(), ferrite_paths::Layout::new(root), RUNTIME_INDEX_URL);
    for c in ["jre-legacy", "java-runtime-gamma", "java-runtime-delta", "java-runtime-epsilon"] {
        let exe = p.ensure(c, &Downloader::new(client.clone()), &CancelToken::default(), &|_| {}).unwrap();
        println!("{}", exe.parent().unwrap().parent().unwrap().display());
    }
}
