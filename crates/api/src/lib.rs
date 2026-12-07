use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Json, Response as HttpResponse};
use axum::routing::{get, post};
use oxitrace_daemon::{Client, Endpoint};
use oxitrace_protocol::{JobId, Request, Response, RouteOptions};
use serde::Deserialize;
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;

#[derive(Deserialize)]
struct SubmitQuery {
    name: Option<String>,
    deterministic: Option<bool>,
    optimizer: Option<bool>,
    fanout: Option<bool>,
    max_passes: Option<i32>,
    timeout_seconds: Option<u64>,
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> HttpResponse {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

async fn call(endpoint: &Endpoint, request: Request) -> ApiResult<Response> {
    let endpoint = endpoint.clone();
    let response = tokio::task::spawn_blocking(move || {
        Client::connect(&endpoint).and_then(|mut c| c.request(&request))
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("daemon unreachable: {e}")))?;

    match response {
        Response::Error { message } if message.starts_with("unknown job") => {
            Err(ApiError(StatusCode::NOT_FOUND, message))
        }
        Response::Error { message } => Err(ApiError(StatusCode::CONFLICT, message)),
        response => Ok(response),
    }
}

fn unexpected(response: &Response) -> ApiError {
    ApiError(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("unexpected daemon response {response:?}"),
    )
}

async fn submit(
    State(endpoint): State<Endpoint>,
    Query(query): Query<SubmitQuery>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if body.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the request body must be a DSN file".to_string(),
        ));
    }

    let request = Request::Submit {
        file_name: query.name.unwrap_or_else(|| "board.dsn".to_string()),
        dsn: body.to_vec(),
        options: RouteOptions {
            optimizer_enabled: query.optimizer,
            fanout_enabled: query.fanout,
            max_passes: query.max_passes,
            job_timeout_seconds: query.timeout_seconds,
            deterministic: query.deterministic.unwrap_or(false),
            optimizer_threads: None,
            autoroute_threads: None,
            settings: Vec::new(),
            ..Default::default()
        },
    };

    match call(&endpoint, request).await? {
        Response::Submitted { job } => {
            Ok((StatusCode::CREATED, Json(serde_json::json!({ "job": job }))))
        }
        other => Err(unexpected(&other)),
    }
}

async fn jobs(State(endpoint): State<Endpoint>) -> ApiResult<HttpResponse> {
    match call(&endpoint, Request::Jobs).await? {
        Response::Jobs { jobs } => Ok(Json(jobs).into_response()),
        other => Err(unexpected(&other)),
    }
}

async fn job(endpoint: &Endpoint, request: Request) -> ApiResult<HttpResponse> {
    match call(endpoint, request).await? {
        Response::Job { job } => Ok(Json(job).into_response()),
        other => Err(unexpected(&other)),
    }
}

async fn status(
    State(endpoint): State<Endpoint>,
    Path(id): Path<JobId>,
) -> ApiResult<HttpResponse> {
    job(&endpoint, Request::Status { job: id }).await
}

async fn cancel(
    State(endpoint): State<Endpoint>,
    Path(id): Path<JobId>,
) -> ApiResult<HttpResponse> {
    job(&endpoint, Request::Cancel { job: id }).await
}

async fn result(
    State(endpoint): State<Endpoint>,
    Path(id): Path<JobId>,
) -> ApiResult<HttpResponse> {
    match call(&endpoint, Request::Result { job: id }).await? {
        Response::Result { ses, .. } => Ok((
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"job-{id}.ses\""),
                ),
            ],
            ses,
        )
            .into_response()),
        other => Err(unexpected(&other)),
    }
}

async fn events(
    State(endpoint): State<Endpoint>,
    Path(id): Path<JobId>,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    let (sender, receiver) = tokio::sync::mpsc::channel(64);
    let (subscribed, ready) = tokio::sync::oneshot::channel();

    tokio::task::spawn_blocking(move || {
        let mut client = match Client::connect(&endpoint) {
            Ok(client) => client,
            Err(e) => {
                let _ = subscribed.send(Err(ApiError(StatusCode::BAD_GATEWAY, e.to_string())));

                return;
            }
        };

        match client.request(&Request::Subscribe { job: id }) {
            Ok(Response::Subscribed { .. }) => {
                let _ = subscribed.send(Ok(()));
            }
            Ok(Response::Error { message }) => {
                let _ = subscribed.send(Err(ApiError(StatusCode::NOT_FOUND, message)));

                return;
            }
            other => {
                let _ = subscribed.send(Err(ApiError(
                    StatusCode::BAD_GATEWAY,
                    format!("unexpected daemon response {other:?}"),
                )));

                return;
            }
        }

        while let Ok(Some(Response::Event { event })) = client.receive() {
            let Ok(data) = serde_json::to_string(&event) else {
                continue;
            };

            if sender
                .blocking_send(Ok(SseEvent::default().data(data)))
                .is_err()
            {
                return;
            }
        }
    });

    ready
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    Ok(Sse::new(ReceiverStream::new(receiver)))
}

pub fn router(endpoint: Endpoint) -> Router {
    Router::new()
        .route("/api/v1/jobs", post(submit).get(jobs))
        .route("/api/v1/jobs/{id}", get(status))
        .route("/api/v1/jobs/{id}/cancel", post(cancel))
        .route("/api/v1/jobs/{id}/result", get(result))
        .route("/api/v1/jobs/{id}/events", get(events))
        .with_state(endpoint)
}

pub fn run(endpoint: Endpoint, addr: SocketAddr) -> io::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::bind(addr).await?;

            axum::serve(listener, router(endpoint)).await
        })
}
