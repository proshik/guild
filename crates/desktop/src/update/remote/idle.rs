//! Poll TCP below CONNECT and rustls: neither the handshake nor a partial TLS
//! record should see a cancellation poll as a failed read.
use super::{Error, Request};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::{
        Buffers, ConnectProxyConnector, ConnectionDetails, Connector, NextTimeout, RustlsConnector,
        TcpConnector, Transport,
    },
};

// ureq requires 'static transports, but runs the entire blocking exchange on
// its caller's thread. Borrow the operation flag only for that exchange.
scoped_tls::scoped_thread_local!(pub(super) static CANCEL: AtomicBool);

const POLL: Duration = Duration::from_millis(500);
const BLOCKING_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
struct Limits {
    deadline: Instant,
    idle: Duration,
}
impl Limits {
    fn tcp_details<'a>(
        self,
        details: &ConnectionDetails<'a>,
    ) -> Result<ConnectionDetails<'a>, ureq::Error> {
        Ok(ConnectionDetails {
            addrs: details.addrs.clone(),
            // CONNECT inherits the pre-DNS start, but TCP shares a fresh cap across addresses.
            now: (details.current_time)(),
            timeout: self.blocking(details.timeout)?,
            current_time: details.current_time.clone(),
            run_connector: details.run_connector.clone(),
            ..*details
        })
    }
    // DNS (including proxy DNS), TCP connect and writes cannot be resumed.
    // ureq's timeout_connect would also shorten CONNECT and TLS reads.
    fn blocking(self, mut timeout: NextTimeout) -> Result<NextTimeout, ureq::Error> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        timeout.after = timeout.after.min(remaining.min(BLOCKING_TIMEOUT).into());
        if timeout.after.is_zero() || CANCEL.with(|flag| flag.load(Ordering::Acquire)) {
            return Err(ureq::Error::Timeout(timeout.reason));
        }
        Ok(timeout)
    }
}
impl Resolver for Limits {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        DefaultResolver::default().resolve(uri, config, self.blocking(timeout)?)
    }
}
#[derive(Debug)]
struct IdleTransport {
    tcp: Box<dyn Transport>,
    limits: Limits,
}
impl<T: Transport> Connector<T> for Limits {
    type Out = Box<dyn Transport>;
    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<T>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        // CONNECT opens its own connection through this same chain. The
        // returned tunnel already has a pollable TCP stream below any TLS.
        if let Some(tunnel) = chained {
            return Ok(Some(tunnel.boxed()));
        }
        let socket = self.tcp_details(details)?;
        let tcp = TcpConnector::default().connect(&socket, None::<()>)?;
        Ok(tcp.map(|tcp| {
            IdleTransport {
                tcp: tcp.boxed(),
                limits: *self,
            }
            .boxed()
        }))
    }
}
impl Transport for IdleTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.tcp.buffers()
    }
    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.tcp
            .transmit_output(amount, self.limits.blocking(timeout)?)
    }
    fn await_input(&mut self, mut timeout: NextTimeout) -> Result<bool, ureq::Error> {
        let end = self
            .limits
            .deadline
            .min(Instant::now() + self.limits.idle.min(*timeout.after));
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() || CANCEL.with(|flag| flag.load(Ordering::Acquire)) {
                return Err(ureq::Error::Timeout(timeout.reason));
            }
            timeout.after = remaining.min(POLL).into();
            match self.tcp.await_input(timeout) {
                Err(ureq::Error::Timeout(_)) if remaining > POLL => continue,
                result => return result,
            }
        }
    }
    fn is_open(&mut self) -> bool {
        self.tcp.is_open()
    }
}

pub(super) fn agent(
    request: &Request<'_>,
    host: &str,
    network: &guild_session::network::Network,
) -> Result<ureq::Agent, Error> {
    // Redirects each get a fresh agent, so apply Guild's canonical custom
    // bypass to this destination before ureq decides where to resolve it.
    let custom = network
        .policy(guild_session::network::Scope::Guild)
        .map_err(|_| Error::Invalid)?;
    let proxy = if custom.is_some_and(|proxy| proxy.bypasses(host)) {
        None
    } else {
        crate::network::http_policy(network).map_err(|_| Error::Invalid)?
    };
    let remaining = request
        .deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::Timeout)?;
    let config = ureq::Agent::config_builder()
        .proxy(proxy)
        .timeout_global(Some(remaining))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let limits = Limits {
        deadline: request.deadline,
        idle: request.idle,
    };
    let connector =
        ().chain(ConnectProxyConnector::default())
            .chain(limits)
            .chain(RustlsConnector::default());
    Ok(ureq::Agent::with_parts(config, connector, limits))
}

#[test]
fn proxy_dns_does_not_spend_the_tcp_backup_address_budget() {
    use std::sync::Arc;
    use ureq::unversioned::transport::time::Instant as Clock;
    let resolved = Instant::now();
    let limits = Limits {
        deadline: resolved + Duration::from_secs(60),
        idle: super::IDLE_TIMEOUT,
    };
    let details = ConnectionDetails {
        uri: &"http://localhost:8080".parse().unwrap(),
        config: &ureq::Agent::config_builder().build(),
        request_level: false,
        resolver: &limits,
        addrs: {
            let mut addrs = limits.empty();
            addrs.push("[::1]:8080".parse().unwrap());
            addrs.push("127.0.0.1:8080".parse().unwrap());
            addrs
        },
        now: Clock::Exact(resolved - Duration::from_secs(5)),
        current_time: Arc::new(move || Clock::Exact(resolved)),
        run_connector: Arc::new(|_| unreachable!()),
        timeout: NextTimeout {
            after: Duration::from_secs(60).into(),
            reason: ureq::Timeout::Global,
        },
    };
    CANCEL.set(&AtomicBool::new(false), || {
        let tcp = limits.tcp_details(&details).unwrap();
        // ureq splits two addresses 2:1 and checks the overall end after a timeout.
        assert!(tcp.now + tcp.timeout.after > Clock::Exact(resolved + Duration::from_millis(6700)));
        assert_eq!(*tcp.timeout.after, BLOCKING_TIMEOUT);
        let short = Limits {
            deadline: resolved + Duration::from_secs(3),
            ..limits
        };
        let tcp = short.tcp_details(&details).unwrap();
        assert!(tcp.now + tcp.timeout.after <= Clock::Exact(short.deadline));
    });
}
