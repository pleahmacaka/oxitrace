use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::str::FromStr;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericFilePath, GenericNamespaced, Name, NameType, Stream};

use crate::{Request, Response, read_message, write_message};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Local(String),
    Tcp(SocketAddr),
}

impl Default for Endpoint {
    fn default() -> Self {
        Endpoint::Local("oxitrace".to_string())
    }
}

impl FromStr for Endpoint {
    type Err = String;

    fn from_str(text: &str) -> Result<Endpoint, String> {
        match text.strip_prefix("tcp:") {
            Some(addr) => addr
                .parse()
                .map(Endpoint::Tcp)
                .map_err(|e| format!("'{addr}': {e}")),
            None if text.is_empty() => Err("empty endpoint name".to_string()),
            None => Ok(Endpoint::Local(text.to_string())),
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Endpoint::Local(name) => write!(f, "{name}"),
            Endpoint::Tcp(addr) => write!(f, "tcp:{addr}"),
        }
    }
}

pub fn local_name(name: &str) -> io::Result<Name<'static>> {
    if GenericNamespaced::is_supported() {
        format!("{name}.sock").to_ns_name::<GenericNamespaced>()
    } else {
        std::env::temp_dir()
            .join(format!("{name}.sock"))
            .to_fs_name::<GenericFilePath>()
    }
}

pub trait Duplex: Read + Write + Send {}

impl<T: Read + Write + Send> Duplex for T {}

pub struct Client {
    reader: BufReader<Box<dyn Duplex>>,
}

impl Client {
    pub fn connect(endpoint: &Endpoint) -> io::Result<Client> {
        let stream: Box<dyn Duplex> = match endpoint {
            Endpoint::Local(name) => Box::new(Stream::connect(local_name(name)?)?),
            Endpoint::Tcp(addr) => Box::new(TcpStream::connect(addr)?),
        };

        Ok(Client {
            reader: BufReader::new(stream),
        })
    }

    pub fn request(&mut self, request: &Request) -> io::Result<Response> {
        write_message(self.reader.get_mut(), request)?;

        self.receive()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "daemon closed the connection")
        })
    }

    pub fn receive(&mut self) -> io::Result<Option<Response>> {
        read_message(&mut self.reader)
    }
}
