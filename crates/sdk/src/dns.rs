//! Host names resolved once and kept: HTTP clients resolve a name for every
//! new connection, by default with the system's `getaddrinfo` on a blocking
//! thread. That call is slow under load (on macOS it is serialised process
//! wide), so each new connection would wait for it. Here a name is looked
//! up once and kept for `ttl` (`DECYRA_DNS_TTL_SECONDS`); after that the
//! kept addresses still serve while one lookup in the background renews
//! them. A failed renewal keeps the old addresses. A TTL of 0 looks up
//! every time, as the clients do on their own.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long resolved addresses are kept, unless configured.
pub const DEFAULT_TTL: Duration = Duration::from_secs(30);

static TTL: OnceLock<Duration> = OnceLock::new();

/// Sets how long addresses are kept; takes effect only before the first lookup.
pub fn configure(ttl: Duration) {
    let _ = TTL.set(ttl);
}

fn ttl() -> Duration {
    *TTL.get_or_init(|| DEFAULT_TTL)
}

#[derive(Default)]
struct Host {
    addresses: Option<(Arc<[IpAddr]>, Instant)>,
    renewing: bool,
}

type Hosts = Mutex<HashMap<String, Arc<tokio::sync::Mutex<Host>>>>;

fn hosts() -> &'static Hosts {
    static HOSTS: OnceLock<Hosts> = OnceLock::new();
    HOSTS.get_or_init(Hosts::default)
}

/// The addresses of `name`; an address literal stands for itself.
pub async fn resolve(name: &str) -> io::Result<Arc<[IpAddr]>> {
    if let Ok(ip) = name.trim_start_matches('[').trim_end_matches(']').parse() {
        return Ok(Arc::from([ip]));
    }
    let ttl = ttl();
    if ttl.is_zero() {
        return lookup(name).await;
    }
    let host = {
        let mut hosts = hosts().lock().unwrap_or_else(PoisonError::into_inner);
        hosts.entry(name.to_owned()).or_default().clone()
    };
    // Held while the first lookup of a name runs, so callers wait for one.
    let mut entry = host.lock().await;
    match entry.addresses.clone() {
        Some((addresses, at)) if at.elapsed() < ttl => Ok(addresses),
        Some((addresses, _)) => {
            if !entry.renewing {
                entry.renewing = true;
                tokio::spawn(renew(name.to_owned(), host.clone()));
            }
            Ok(addresses)
        }
        None => {
            let addresses = lookup(name).await?;
            entry.addresses = Some((addresses.clone(), Instant::now()));
            Ok(addresses)
        }
    }
}

/// `resolve` with a port, as socket addresses.
pub async fn resolve_port(name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let addresses = resolve(name).await?;
    Ok(addresses
        .iter()
        .map(|ip| SocketAddr::new(*ip, port))
        .collect())
}

async fn renew(name: String, host: Arc<tokio::sync::Mutex<Host>>) {
    let found = lookup(&name).await;
    let mut entry = host.lock().await;
    entry.renewing = false;
    match found {
        Ok(addresses) => entry.addresses = Some((addresses, Instant::now())),
        Err(error) => {
            tracing::warn!(host = %name, %error, "name lookup failed; keeping the old addresses");
        }
    }
}

async fn lookup(name: &str) -> io::Result<Arc<[IpAddr]>> {
    let found: Vec<IpAddr> = tokio::net::lookup_host((name, 0))
        .await?
        .map(|address| address.ip())
        .collect();
    if found.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no address"));
    }
    Ok(found.into())
}
