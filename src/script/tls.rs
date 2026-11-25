//! Encrypted connections for WebSockets.
//!
//! Servers are checked against the certificates the system trusts, as `curl` does.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Where systems keep the certificates they trust.
const BUNDLES: [&str; 6] = [
    "/etc/ssl/cert.pem",
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/usr/local/share/certs/ca-root-nss.crt",
];

fn trusted() -> std::result::Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Option<Arc<ClientConfig>>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let chosen = std::env::var_os("SSL_CERT_FILE");
        let path = chosen.as_deref().map(Path::new).or_else(|| {
            let known = BUNDLES.iter().map(Path::new);
            known.into_iter().find(|path| path.is_file())
        })?;
        let mut roots = RootCertStore::empty();
        let found = CertificateDer::pem_file_iter(path).ok()?;
        roots.add_parsable_certificates(found.flatten());
        (!roots.is_empty()).then(|| Arc::new(config(roots)))
    });
    config
        .clone()
        .ok_or_else(|| "the system has no list of trusted certificates".to_owned())
}

fn config(roots: RootCertStore) -> ClientConfig {
    ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

struct Shared {
    connection: Mutex<ClientConnection>,
    stream: TcpStream,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, ClientConnection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends what is waiting. The lock is held meanwhile, as records must stay in order.
    fn flush(&self, connection: &mut ClientConnection) -> Result<()> {
        while connection.wants_write() {
            connection.write_tls(&mut &self.stream)?;
        }
        Ok(())
    }
}

/// What the server says.
pub struct Reader(Arc<Shared>);

/// What is said to the server.
pub struct Writer(Arc<Shared>);

/// Encrypts a connection to `host`, making sure it is who answers.
pub fn open(stream: TcpStream, host: &str) -> std::result::Result<(Reader, Writer), String> {
    open_with(stream, host, trusted()?).map_err(|error| error.to_string())
}

fn open_with(
    mut stream: TcpStream,
    host: &str,
    config: Arc<ClientConfig>,
) -> Result<(Reader, Writer)> {
    let name = ServerName::try_from(host.to_owned()).map_err(Error::other)?;
    let mut connection = ClientConnection::new(config, name).map_err(Error::other)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    while connection.is_handshaking() {
        connection.complete_io(&mut stream)?;
    }
    stream.set_read_timeout(None)?;
    let shared = Arc::new(Shared {
        connection: Mutex::new(connection),
        stream,
    });
    Ok((Reader(Arc::clone(&shared)), Writer(shared)))
}

impl Read for Reader {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let mut received = [0; 16_384];
        loop {
            match self.0.lock().reader().read(buffer) {
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                result => return result,
            }
            // Waiting happens without the lock, so that messages can go out meanwhile.
            let count = (&self.0.stream).read(&mut received)?;
            let mut connection = self.0.lock();
            let mut rest = &received[..count];
            loop {
                connection.read_tls(&mut rest)?;
                let state = connection.process_new_packets();
                self.0.flush(&mut connection)?;
                state.map_err(Error::other)?;
                if rest.is_empty() {
                    break;
                }
            }
        }
    }
}

impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let mut connection = self.0.lock();
        let count = connection.writer().write(data)?;
        self.0.flush(&mut connection)?;
        Ok(count)
    }

    fn flush(&mut self) -> Result<()> {
        self.0.flush(&mut self.0.lock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn listen(answer: &'static [u8]) -> Result<TcpStream> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.read(&mut [0; 512]);
                let _ = stream.write_all(answer);
            }
        });
        TcpStream::connect(address)
    }

    #[test]
    fn the_system_trusts_someone() {
        // Not every machine tests run on has a list, but a list must not be empty.
        if BUNDLES.iter().any(|path| Path::new(path).is_file()) {
            assert!(trusted().is_ok());
        }
    }

    #[test]
    fn servers_that_do_not_speak_tls_are_refused() -> Result<()> {
        for answer in [
            &b""[..],
            b"HTTP/1.1 400 Bad Request\r\n\r\n",
            b"\x16\x03\x03\x00\x02\x02\x00",
        ] {
            let roots = RootCertStore::empty();
            let opened = open_with(listen(answer)?, "localhost", Arc::new(config(roots)));
            assert!(opened.is_err());
        }
        assert!(open(listen(b"")?, "not a name").is_err());
        Ok(())
    }
}
