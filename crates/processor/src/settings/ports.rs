//! The ports of `server.yaml` (`http: {port, admin_port}`, the bundle's
//! `Listener`) as defaults: `DECYRA_LISTEN` and `DECYRA_ADMIN_LISTEN` win.
//! Read once at start, so a changed port applies at the next start.

use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::path::Path;

use super::Settings;

impl Settings {
    /// The bundle's ports where `DECYRA_LISTEN` or `DECYRA_ADMIN_LISTEN` is unset.
    pub(super) fn with_env_ports(self) -> Self {
        let set = |name: &str| std::env::var_os(name).is_some();
        self.with_bundle_ports((set("DECYRA_LISTEN"), set("DECYRA_ADMIN_LISTEN")))
    }

    /// The bundle's ports on all interfaces, for each address the
    /// environment does not set (`set`: request port, admin port).
    #[must_use]
    pub fn with_bundle_ports(mut self, set: (bool, bool)) -> Self {
        if set.0 && set.1 {
            return self;
        }
        let (port, admin) = ports(&self.bundle);
        let any = |p: u16| SocketAddr::from((Ipv4Addr::UNSPECIFIED, p));
        if let Some(p) = port.filter(|_| !set.0) {
            self.listen = any(p);
        }
        if let Some(p) = admin.filter(|_| !set.1) {
            self.admin_listen = Some(any(p));
        }
        self
    }
}

/// `port` and `adminPort` of the bundle's `Listener`; none when the folder
/// holds no bundle (yet), e.g. the cache of a pulling process.
fn ports(bundle: &Path) -> (Option<u16>, Option<u16>) {
    let Ok((bundle, _)) = decyra_model::load_dir_partly(bundle) else {
        return (None, None);
    };
    (bundle.listeners.values().next()).map_or((None, None), |l| {
        (
            l.spec.port.map(NonZeroU16::get),
            l.spec.admin_port.map(NonZeroU16::get),
        )
    })
}
