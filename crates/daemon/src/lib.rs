use std::io::{self, BufReader};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use interprocess::local_socket::ListenerOptions;
use interprocess::local_socket::prelude::*;
use oxitrace_analytics::{AnalyticsSink, NullSink};
pub use oxitrace_protocol::transport::{Client, Endpoint};
use oxitrace_protocol::transport::{Duplex, local_name};
use oxitrace_protocol::{JobId, Request, Response, read_message, write_message};
use oxitrace_scheduler::{Scheduler, SchedulerConfig, Sessions, session_request};

enum Acceptor {
    Local(interprocess::local_socket::Listener),
    Tcp(TcpListener),
}

impl Acceptor {
    fn bind(endpoint: &Endpoint) -> io::Result<Acceptor> {
        match endpoint {
            Endpoint::Local(name) => ListenerOptions::new()
                .name(local_name(name)?)
                .try_overwrite(true)
                .create_sync()
                .map(Acceptor::Local),
            Endpoint::Tcp(addr) => TcpListener::bind(addr).map(Acceptor::Tcp),
        }
    }

    fn accept(&self) -> io::Result<Box<dyn Duplex>> {
        match self {
            Acceptor::Local(listener) => Ok(Box::new(listener.accept()?)),
            Acceptor::Tcp(listener) => Ok(Box::new(listener.accept()?.0)),
        }
    }
}

pub fn serve(endpoints: &[Endpoint], config: SchedulerConfig) -> io::Result<()> {
    serve_with_analytics(endpoints, config, Arc::new(NullSink))
}

struct State {
    scheduler: Scheduler,
    sessions: Sessions,
}

pub fn serve_with_analytics(
    endpoints: &[Endpoint],
    config: SchedulerConfig,
    analytics: Arc<dyn AnalyticsSink>,
) -> io::Result<()> {
    let acceptors = endpoints
        .iter()
        .map(Acceptor::bind)
        .collect::<io::Result<Vec<_>>>()?;
    let state = Arc::new(State {
        scheduler: Scheduler::with_analytics(config, analytics),
        sessions: Sessions::default(),
    });
    let stopping = Arc::new(AtomicBool::new(false));
    let endpoints = Arc::new(endpoints.to_vec());

    let threads: Vec<_> = acceptors
        .into_iter()
        .map(|acceptor| {
            let state = Arc::clone(&state);
            let stopping = Arc::clone(&stopping);
            let endpoints = Arc::clone(&endpoints);

            std::thread::spawn(move || accept_loop(&acceptor, &state, &stopping, &endpoints))
        })
        .collect();

    for thread in threads {
        let _ = thread.join();
    }

    Ok(())
}

fn accept_loop(
    acceptor: &Acceptor,
    state: &Arc<State>,
    stopping: &Arc<AtomicBool>,
    endpoints: &Arc<Vec<Endpoint>>,
) {
    while !stopping.load(Ordering::SeqCst) {
        let Ok(connection) = acceptor.accept() else {
            continue;
        };

        if stopping.load(Ordering::SeqCst) {
            break;
        }

        let state = Arc::clone(state);
        let stopping = Arc::clone(stopping);
        let endpoints = Arc::clone(endpoints);
        std::thread::spawn(move || {
            if handle(connection, &state) == Flow::Shutdown {
                stopping.store(true, Ordering::SeqCst);

                for endpoint in endpoints.iter() {
                    let _ = Client::connect(endpoint);
                }
            }
        });
    }
}

#[derive(PartialEq, Eq)]

enum Flow {
    Closed,
    Shutdown,
}

fn handle(connection: Box<dyn Duplex>, state: &State) -> Flow {
    let scheduler = &state.scheduler;
    let mut reader = BufReader::new(connection);

    while let Ok(Some(request)) = read_message::<_, Request>(&mut reader) {
        let response = match request {
            Request::Shutdown => {
                let _ = write_message(reader.get_mut(), &Response::Ok);

                return Flow::Shutdown;
            }
            Request::Subscribe { job } => {
                subscribe(reader.get_mut(), scheduler, job);

                return Flow::Closed;
            }
            Request::SessionLoad {
                file_name,
                dsn,
                options,
            } => match state.sessions.load(file_name, dsn, options) {
                Ok((session, summary)) => Response::Session {
                    session: session.id,
                    summary,
                },
                Err(message) => Response::Error { message },
            },
            Request::Sessions => Response::Sessions {
                sessions: state.sessions.list(),
            },
            Request::Session { session, op } => {
                session_request(scheduler, &state.sessions, session, op)
            }
            other => respond(scheduler, other),
        };

        if write_message(reader.get_mut(), &response).is_err() {
            break;
        }
    }

    Flow::Closed
}

fn unknown(job: JobId) -> Response {
    Response::Error {
        message: format!("unknown job {job}"),
    }
}

fn respond(scheduler: &Scheduler, request: Request) -> Response {
    let job_response = |job: JobId, info: Option<_>| match info {
        Some(info) => Response::Job { job: info },
        None => unknown(job),
    };

    match request {
        Request::Ping => Response::Pong {
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        Request::Submit {
            file_name,
            dsn,
            options,
        } => Response::Submitted {
            job: scheduler.submit(file_name, dsn, options),
        },
        Request::Jobs => Response::Jobs {
            jobs: scheduler.jobs(),
        },
        Request::Status { job } => job_response(job, scheduler.info(job)),
        Request::Cancel { job } => job_response(job, scheduler.cancel(job)),
        Request::Pause { job } => job_response(job, scheduler.pause(job, true)),
        Request::Resume { job } => job_response(job, scheduler.pause(job, false)),
        Request::Result { job } => match scheduler.result(job) {
            Some((info, Some(ses))) => Response::Result { job: info, ses },
            Some((info, None)) => Response::Error {
                message: format!("job {} has no result ({:?})", info.id, info.state),
            },
            None => unknown(job),
        },
        Request::Shutdown
        | Request::Subscribe { .. }
        | Request::SessionLoad { .. }
        | Request::Sessions
        | Request::Session { .. } => Response::Error {
            message: "unexpected request".to_string(),
        },
    }
}

fn subscribe(writer: &mut dyn Duplex, scheduler: &Scheduler, job: JobId) {
    let (Some(info), Some(events)) = (scheduler.info(job), scheduler.subscribe(job)) else {
        let _ = write_message(writer, &unknown(job));

        return;
    };

    if write_message(writer, &Response::Subscribed { job: info }).is_err() {
        return;
    }

    for event in events {
        if write_message(writer, &Response::Event { event }).is_err() {
            return;
        }
    }
}
