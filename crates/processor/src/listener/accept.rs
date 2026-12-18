//! The accept loop of the request port: each connection is served as the
//! active revision's `Listener` says (`super::Serving`), with the verified
//! client certificate on each of its requests. On shutdown it stops
//! accepting and lets open connections finish their requests, like
//! `axum::serve` with graceful shutdown.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::Request;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::ServiceExt;
use tracing::{debug, warn};

use super::{ClientCert, Serving};
use crate::runtime::Runtime;

/// A client that does not finish the TLS handshake in this time is dropped.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// Serves `app` on `listener` until `shutdown` completes, then waits for
/// the open connections.
pub async fn serve(
    listener: TcpListener,
    rt: Arc<Runtime>,
    app: Router,
    shutdown: impl Future<Output = ()>,
) {
    let stop = CancellationToken::new();
    let connections = TaskTracker::new();
    if let Some(every) = rt.settings.tls_reload_every {
        tokio::spawn(super::reload::run(rt.clone(), every, stop.clone()));
    }
    let mut shutdown = pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = &mut shutdown => break,
        };
        match accepted {
            Ok((tcp, _)) => {
                let serving = rt
                    .current()
                    .map_or_else(Arc::default, |r| r.serving.clone());
                connections.spawn(connection(tcp, serving, app.clone(), stop.clone()));
            }
            Err(e) if is_connection_error(&e) => {}
            // Out of file descriptors and the like: wait instead of spinning.
            Err(e) => {
                warn!(error = %e, "accept failed");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    drop(listener);
    stop.cancel();
    connections.close();
    connections.wait().await;
}

fn is_connection_error(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
    matches!(
        e.kind(),
        ConnectionRefused | ConnectionAborted | ConnectionReset
    )
}

async fn connection(tcp: TcpStream, serving: Arc<Serving>, app: Router, stop: CancellationToken) {
    let Some(acceptor) = serving.tls.as_ref().map(super::Tls::acceptor) else {
        return http(tcp, None, &serving, app, stop).await;
    };
    let handshake = tokio::select! {
        done = tokio::time::timeout(HANDSHAKE, acceptor.accept(tcp)) => done,
        () = stop.cancelled() => return,
    };
    let tls = match handshake {
        Ok(Ok(tls)) => tls,
        // A refused client certificate ends here too; the reason is only logged.
        Ok(Err(e)) => return debug!(error = %e, "tls handshake failed"),
        Err(_) => return debug!("tls handshake timed out"),
    };
    let client = (tls.get_ref().1.peer_certificates())
        .and_then(|certs| certs.first())
        .and_then(|cert| ClientCert::of(cert));
    http(tls, client, &serving, app, stop).await;
}

/// HTTP/1.1 (and HTTP/2 unless turned off) on one connection.
async fn http<I>(
    io: I,
    client: Option<ClientCert>,
    serving: &Serving,
    app: Router,
    stop: CancellationToken,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut builder = Builder::new(TokioExecutor::new());
    builder.http1().keep_alive(serving.keep_alive);
    if let Some(idle) = serving.idle {
        // hyper starts this timer whenever the connection waits for a
        // request head, so on a kept-alive connection it is the idle limit.
        (builder.http1())
            .timer(TokioTimer::new())
            .header_read_timeout(idle);
    }
    let builder = if serving.http2 {
        builder
    } else {
        builder.http1_only()
    };
    let app = app.map_request(move |mut request: Request<_>| {
        if let Some(client) = &client {
            request.extensions_mut().insert(client.clone());
        }
        request
    });
    let service = TowerToHyperService::new(app);
    let mut conn = pin!(builder.serve_connection_with_upgrades(TokioIo::new(io), service));
    tokio::select! {
        result = conn.as_mut() => {
            if let Err(e) = result {
                debug!(error = %e, "connection ended with an error");
            }
        }
        () = stop.cancelled() => {
            conn.as_mut().graceful_shutdown();
            let _ = conn.await;
        }
    }
}
