use std::path::PathBuf;
use std::time::Duration;

use nng::options::{Options, RecvTimeout, SendTimeout};
use nng::{Protocol, Socket};
use prost::{Message, Name};
use prost_types::Any;

use crate::proto::kiapi::common::{ApiRequest, ApiRequestHeader, ApiResponse, ApiStatusCode};

const BUSY_RETRIES: u32 = 100;
const BUSY_WAIT: Duration = Duration::from_millis(100);

pub struct KiCadClient {
    socket: Socket,
    token: String,
    client_name: String,
}

impl KiCadClient {
    pub fn connect(
        socket_uri: &str,
        token: Option<String>,
        timeout: Duration,
    ) -> Result<KiCadClient, String> {
        let socket = Socket::new(Protocol::Req0).map_err(|e| e.to_string())?;
        socket
            .set_opt::<SendTimeout>(Some(timeout))
            .map_err(|e| e.to_string())?;
        socket
            .set_opt::<RecvTimeout>(Some(timeout))
            .map_err(|e| e.to_string())?;
        socket
            .dial(socket_uri)
            .map_err(|e| format!("cannot reach KiCad at {socket_uri}: {e}"))?;

        Ok(KiCadClient {
            socket,
            token: token.unwrap_or_default(),
            client_name: format!("oxitrace-{}", std::process::id()),
        })
    }

    pub fn call<Q: Name, R: Name + Default>(&mut self, request: &Q) -> Result<R, String> {
        let message = Any::from_msg(request).map_err(|e| e.to_string())?;

        for _ in 0..BUSY_RETRIES {
            let envelope = ApiRequest {
                header: Some(ApiRequestHeader {
                    kicad_token: self.token.clone(),
                    client_name: self.client_name.clone(),
                }),
                message: Some(message.clone()),
            };
            self.socket
                .send(envelope.encode_to_vec().as_slice())
                .map_err(|(_, e)| format!("{}: {e}", Q::NAME))?;
            let reply = self
                .socket
                .recv()
                .map_err(|e| format!("{}: {e}", Q::NAME))?;
            let response = ApiResponse::decode(reply.as_slice()).map_err(|e| e.to_string())?;

            if self.token.is_empty()
                && let Some(header) = &response.header
            {
                self.token.clone_from(&header.kicad_token);
            }

            let status = response.status.unwrap_or_default();

            match ApiStatusCode::try_from(status.status) {
                Ok(ApiStatusCode::AsOk) => {
                    return response
                        .message
                        .ok_or_else(|| format!("{}: empty response", Q::NAME))?
                        .to_msg::<R>()
                        .map_err(|e| format!("{}: {e}", Q::NAME));
                }
                Ok(ApiStatusCode::AsBusy) => std::thread::sleep(BUSY_WAIT),
                code => {
                    let code = code.map_or("unknown status", |c| c.as_str_name());

                    return Err(format!(
                        "{} failed: {code} {}",
                        Q::NAME,
                        status.error_message
                    ));
                }
            }
        }

        Err(format!("{}: KiCad stayed busy", Q::NAME))
    }
}

pub fn socket_from_env() -> String {
    match std::env::var("KICAD_API_SOCKET") {
        Ok(socket) if !socket.is_empty() => normalize_socket_uri(&socket),
        _ => normalize_socket_uri(&default_socket_path().to_string_lossy()),
    }
}

pub fn token_from_env() -> Option<String> {
    std::env::var("KICAD_API_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
}

fn normalize_socket_uri(socket: &str) -> String {
    if socket.contains("://") {
        socket.to_string()
    } else {
        format!("ipc://{socket}")
    }
}

fn default_socket_path() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir().join("kicad").join("api.sock");
    }

    let flatpak = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".var/app/org.kicad.KiCad/cache/tmp/kicad/api.sock"));

    match flatpak {
        Some(path) if path.exists() => path,
        _ => PathBuf::from("/tmp/kicad/api.sock"),
    }
}
