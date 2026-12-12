//! Device-only HTTPS transport. Pairing supplies the trusted profile certificate.
use super::{IO_LIMIT, LONG_POLL, read_private, save_private};
use anyhow::Result;
use axum::Router;
use hyper::{
    server::conn::http1,
    service::{Service, service_fn},
};
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
};
use tokio::{net::TcpListener, sync::Notify, task::JoinSet, time::timeout};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
};

const IDENTITY: &str = "tls-identity.json";
const CONNECTIONS: usize = 64;

#[derive(Serialize, Deserialize)]
struct Identity {
    #[serde(default = "loopback")]
    host: String,
    certificate: Vec<u8>,
    key: Vec<u8>,
}

fn loopback() -> String {
    Ipv4Addr::LOCALHOST.to_string()
}

impl Identity {
    fn load(home: &Path, host: &str) -> Result<Self> {
        let path = home.join(IDENTITY);
        match path.symlink_metadata() {
            Ok(_) => {
                let identity: Self = read_private(&path)?;
                anyhow::ensure!(
                    identity.host == host,
                    "The server name differs from the saved TLS identity."
                );
                return Ok(identity);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let pair = rcgen::generate_simple_self_signed(vec![host.to_string()])?;
        let identity = Self {
            host: host.to_owned(),
            certificate: pair.cert.der().to_vec(),
            key: pair.signing_key.serialize_der(),
        };
        // A partial or mismatched identity must never cause silent key rotation.
        save_private(&path, &identity)?;
        Ok(identity)
    }
}

pub(super) struct Listener {
    pub host: String,
    socket: TcpListener,
    port: u16,
    acceptor: TlsAcceptor,
    certificate: Vec<u8>,
}

impl Listener {
    #[cfg(test)]
    async fn bind(home: &Path, port: u16) -> Result<Self> {
        Self::listen(home, (Ipv4Addr::LOCALHOST, port).into(), loopback()).await
    }

    pub(super) async fn listen(home: &Path, bind: SocketAddr, host: String) -> Result<Self> {
        meeseeks_device::pairing::validate_host(&host)?;
        let socket = TcpListener::bind(bind).await?;
        let port = socket.local_addr()?.port();
        let Identity {
            certificate,
            key,
            host,
        } = Identity::load(home, &host)?;
        let config =
            rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(certificate.clone())],
                    PrivatePkcs8KeyDer::from(key).into(),
                )?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        Ok(Self {
            host,
            socket,
            port,
            acceptor,
            certificate,
        })
    }

    pub(super) fn port(&self) -> u16 {
        self.port
    }

    pub(super) fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    pub(super) async fn serve(self, app: Router) -> Result<()> {
        let mut clients = JoinSet::new();
        loop {
            let (stream, _) = tokio::select! {
                socket = self.socket.accept(), if clients.len() < CONNECTIONS => socket?,
                _ = clients.join_next(), if !clients.is_empty() => continue,
            };
            let acceptor = self.acceptor.clone();
            let service = TowerToHyperService::new(app.clone());
            clients.spawn(async move {
                let _ = stream.set_nodelay(true);
                let Ok(Ok(tls)) = timeout(IO_LIMIT, acceptor.accept(stream)).await else {
                    return;
                };
                // The next poll can share this TLS session. Its deadline starts with its own headers.
                let started = Notify::new();
                let requests = service_fn(|request| {
                    started.notify_one();
                    service.call(request)
                });
                let http = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(IO_LIMIT)
                    .serve_connection(TokioIo::new(tls), requests);
                tokio::pin!(http);
                loop {
                    tokio::select! {
                        _ = &mut http => break,
                        _ = started.notified() => continue,
                        _ = tokio::time::sleep(LONG_POLL + 2 * IO_LIMIT) => break,
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{response::Redirect, routing::post};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    #[tokio::test]
    async fn reuse_tls_for_consecutive_requests() -> Result<()> {
        use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let home = tempfile::tempdir()?;
        let server = Listener::bind(home.path(), 0).await?;
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(server.certificate().to_vec()))?;
        let tls = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let socket = tokio::net::TcpStream::connect(server.socket.local_addr()?).await?;
        let serving =
            tokio::spawn(server.serve(Router::new().route("/", post(|| async { "ready" }))));
        let mut conn = tokio_rustls::TlsConnector::from(Arc::new(tls))
            .connect(ServerName::from(Ipv4Addr::LOCALHOST), socket)
            .await?;
        for mode in ["keep-alive", "close"] {
            let request = format!(
                "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: {mode}\r\n\r\n"
            );
            conn.write_all(request.as_bytes()).await?;
            let mut reply = vec![];
            timeout(IO_LIMIT, async {
                while !reply.ends_with(b"ready") {
                    reply.push(conn.read_u8().await?);
                }
                Ok::<_, std::io::Error>(())
            })
            .await??;
            assert!(reply.starts_with(b"HTTP/1.1 200 "));
        }
        serving.abort();
        Ok(())
    }

    #[tokio::test]
    async fn only_the_original_profile_receives_the_request_after_restart() -> Result<()> {
        let home = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let first = Listener::bind(home.path(), 0).await?;
        let trusted = meeseeks_device::pairing::secure_client(first.certificate())?;
        drop(first);

        let server = Listener::bind(home.path(), 0).await?;
        let impostor = Listener::bind(other.path(), 0).await?;
        let delivered = Arc::new(AtomicUsize::new(0));
        let seen = delivered.clone();
        let app = Router::new()
            .route("/forward", post(|| async { Redirect::temporary("/") }))
            .route(
                "/",
                post(move || async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    "ok"
                }),
            );
        assert_eq!(server.socket.local_addr()?.ip(), Ipv4Addr::LOCALHOST);
        let url = format!("https://127.0.0.1:{}/", server.port());
        let wrong = format!("https://127.0.0.1:{}/", impostor.port());
        let serving = tokio::spawn(server.serve(app.clone()));
        let other_serving = tokio::spawn(impostor.serve(app));
        assert!(
            trusted
                .post(url.replace("https:", "http:"))
                .send()
                .await
                .is_err()
        );
        assert!(
            trusted
                .post(format!("{url}forward"))
                .send()
                .await?
                .status()
                .is_redirection()
        );
        assert!(
            trusted
                .post(wrong)
                .body("synthetic")
                .send()
                .await
                .unwrap_err()
                .is_connect()
        );
        assert_eq!(delivered.load(Ordering::SeqCst), 0);
        assert_eq!(
            trusted
                .post(url)
                .body("synthetic")
                .send()
                .await?
                .text()
                .await?,
            "ok"
        );
        assert_eq!(delivered.load(Ordering::SeqCst), 1);
        serving.abort();
        other_serving.abort();
        Ok(())
    }

    #[tokio::test]
    async fn refuse_exposed_or_mismatched_identity_without_replacing_it() -> Result<()> {
        let home = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let path = home.path().join(IDENTITY);
        let original = Listener::bind(home.path(), 0).await?;
        drop(original);
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(Listener::bind(home.path(), 0).await.is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        let mut mixed: Identity = serde_json::from_slice(&fs::read(&path)?)?;
        let other = tempfile::tempdir()?;
        mixed.certificate = Listener::bind(other.path(), 0)
            .await?
            .certificate()
            .to_vec();
        let bytes = serde_json::to_vec(&mixed)?;
        fs::write(&path, &bytes)?;
        assert!(Listener::bind(home.path(), 0).await.is_err());
        assert!(fs::read(&path)? == bytes);
        Ok(())
    }
}
