//! Kilit without an installation, for trying it with made-up keys:
//!
//! ```text
//! cargo run -p kilit --example demo
//! ```
//!
//! It runs the real service code with three pretend parts: keys are only in memory, `kilit
//! approve` needs no password, and every approved host is a small server in here. So no key
//! leaves this computer. Requests to hosts that you did not approve go to the real ones, as
//! always. Never give it a real key.

#[cfg(unix)]
fn main() -> std::io::Result<()> {
    demo::main()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("This demo is for macOS and Linux.");
}

#[cfg(unix)]
mod demo {
    use kilit_core::{Approver, Entry, Peer, Service, Upstream, Vault, serve};
    use kilit_platform::{Socket, describe};
    use std::collections::HashMap;
    use std::io;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::{TlsAcceptor, rustls};

    /// Where the pretend server is. Real clients check its certificate.
    const HOSTS: [&str; 3] = ["fal.run", "*.fal.run", "api.example.com"];

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<HashMap<String, Entry>>>);

    impl Vault for Memory {
        fn names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
        fn get(&self, name: &str) -> Result<Option<Entry>, String> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn put(&self, name: &str, entry: &Entry) -> Result<(), String> {
            self.0.lock().unwrap().insert(name.into(), entry.clone());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }

    /// Whoever answers in `kilit approve` is taken for the human.
    struct Pretend;

    impl Approver for Pretend {
        fn direct(&self) -> bool {
            false
        }
        fn authenticate(&self, _: &Peer, reason: &str) -> Result<bool, String> {
            println!("Here the system would ask for your password or finger to {reason}.");
            Ok(true)
        }
    }

    #[tokio::main]
    pub async fn main() -> io::Result<()> {
        // Not the usual folder for temporary files: macOS limits the length of a socket's path.
        let mut _temporary = None;
        let dir: PathBuf = match std::env::args_os().nth(1) {
            Some(dir) => dir.into(),
            None => {
                let dir = tempfile::Builder::new().prefix("kilit-demo-").tempdir_in("/tmp")?;
                _temporary.insert(dir).path().into()
            }
        };
        std::fs::create_dir_all(&dir)?;
        let keys = Memory::default();
        let history = dir.join("history");
        let service = Service {
            upstream: server(keys.clone()).await?,
            open_vault: Box::new(move |_| Ok(Arc::new(keys.clone()))),
            history: Box::new(move |_| history.clone()),
            approver: Arc::new(Pretend),
            wait: Duration::from_secs(90),
            pause: Duration::ZERO,
        };
        let socket = Socket::bind(&dir.join("secretd.sock"), None, describe).await?;
        println!("A pretend Kilit runs until you press Ctrl+C. Use made-up keys only.");
        println!("In every other terminal, first run:\n\n    export KILIT_DIR={}\n", dir.display());
        println!("Its pretend hosts are {}. They accept the key that you save.\n", HOSTS.join(", "));
        tokio::select! {
            () = serve(socket, service) => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        Ok(())
    }

    async fn server(keys: Memory) -> io::Result<Upstream> {
        let made = rcgen::generate_simple_self_signed(HOSTS.map(String::from)).map_err(io::Error::other)?;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(made.cert.der().clone()).map_err(io::Error::other)?;
        let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
        let config =
            rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .and_then(|c| c.with_no_client_auth().with_single_cert(vec![made.cert.der().clone()], key))
                .map_err(io::Error::other)?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (acceptor, keys) = (acceptor.clone(), keys.clone());
                tokio::spawn(async move {
                    let mut tls = acceptor.accept(tcp).await?;
                    let request = receive(&mut tls).await?;
                    tls.write_all(answer(&request, &keys).as_bytes()).await?;
                    tls.shutdown().await
                });
            }
        });
        Ok(Upstream::fixed(address, roots))
    }

    /// The whole request, so that the client does not see a broken connection.
    async fn receive(from: &mut (impl AsyncRead + Unpin)) -> io::Result<String> {
        let (mut data, mut buf) = (Vec::new(), [0; 4096]);
        loop {
            let text = String::from_utf8_lossy(&data).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let head = head.to_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length: ")?.trim().parse().ok());
                let complete = match length {
                    Some(length) => body.len() >= length,
                    None => !head.contains("transfer-encoding: chunked") || body.ends_with("0\r\n\r\n"),
                };
                if complete {
                    return Ok(text);
                }
            }
            match from.read(&mut buf).await? {
                0 => return Ok(text),
                n if data.len() < 1 << 20 => data.extend_from_slice(&buf[..n]),
                _ => return Err(io::Error::other("too long")),
            }
        }
    }

    fn answer(request: &str, keys: &Memory) -> String {
        let head = request.split("\r\n\r\n").next().unwrap_or_default();
        let has = |key: &str| head.lines().any(|l| l.ends_with(&format!(" {key}")));
        let accepted = keys.0.lock().unwrap().values().any(|e| has(&e.value));
        println!("{}  {}", if accepted { "200" } else { "401" }, head.lines().next().unwrap_or_default());
        let (status, body) = if !accepted {
            ("401 Unauthorized", r#"{"error":"the pretend server got no key that is saved"}"#)
        } else if head.contains("/fal-ai/") {
            // A small picture, for examples/image-page.
            const PICTURE: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 160 90'%3E%3Crect width='160' height='90' fill='%23f97316'/%3E%3Ctext x='80' y='50' text-anchor='middle' font-family='sans-serif' font-size='11'%3EA pretend picture%3C/text%3E%3C/svg%3E";
            return reply("200 OK", &format!(r#"{{"images":[{{"url":"{PICTURE}"}}]}}"#));
        } else {
            ("200 OK", r#"{"ok":true,"account":"demo"}"#)
        };
        reply(status, body)
    }

    fn reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }
}
