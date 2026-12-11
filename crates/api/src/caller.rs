//! Works out who sent a request.

use std::net::{IpAddr, SocketAddr};

use application::identity::Caller;
use axum::{
    extract::{ConnectInfo, Request},
    http::{HeaderMap, header},
};
use uuid::Uuid;

/// `trusted_proxies`: how many servers of our host's a request passes through.
pub fn identify(request: &Request, trusted_proxies: usize) -> Caller {
    let headers = request.headers();
    let connected = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let ip = forwarded_for(headers, trusted_proxies).or(connected.map(|info| info.0.ip()));

    Caller {
        ip: ip.map(|ip| ip.to_canonical()),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        // Always a new id: one sent by the client could fake entries in our logs.
        request_id: Uuid::new_v4(),
    }
}

/// Each proxy adds the address it heard from to the end of `X-Forwarded-For`. Anything
/// before the ones our proxies added came from the client, and may be a lie.
fn forwarded_for(headers: &HeaderMap, trusted_proxies: usize) -> Option<IpAddr> {
    let lines = headers.get_all("x-forwarded-for").iter().rev();
    let newest_first = lines.flat_map(|line| line.to_str().unwrap_or_default().rsplit(','));
    newest_first
        .take(trusted_proxies)
        .nth(trusted_proxies.checked_sub(1)?)?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use axum::body::Body;

    use super::{ConnectInfo, IpAddr, Request, SocketAddr, identify};

    const CONNECTED: &str = "10.0.0.1";

    /// The address we'd believe, given these `X-Forwarded-For` lines.
    fn ip(lines: &[&str], trusted_proxies: usize) -> String {
        let mut request = Request::new(Body::empty());
        let address: IpAddr = CONNECTED.parse().expect("address");
        let connected = ConnectInfo(SocketAddr::from((address, 5000)));
        request.extensions_mut().insert(connected);
        for line in lines {
            let value = line.parse().expect("header");
            request.headers_mut().append("x-forwarded-for", value);
        }
        let caller = identify(&request, trusted_proxies);
        caller.ip.expect("an address").to_string()
    }

    #[test]
    fn without_proxies_the_header_is_ignored() {
        assert_eq!(ip(&["1.1.1.1"], 0), CONNECTED);
    }

    #[test]
    fn believes_only_what_our_proxies_added() {
        assert_eq!(ip(&["6.6.6.6, 1.1.1.1"], 1), "1.1.1.1");
        assert_eq!(ip(&["6.6.6.6, 1.1.1.1, 10.0.0.2"], 2), "1.1.1.1");
        // Several lines mean the same as one long line.
        assert_eq!(ip(&["6.6.6.6", "1.1.1.1"], 1), "1.1.1.1");
    }

    #[test]
    fn a_missing_or_broken_header_falls_back_to_the_connection() {
        assert_eq!(ip(&[], 1), CONNECTED);
        assert_eq!(ip(&["nonsense"], 1), CONNECTED);
        assert_eq!(ip(&["1.1.1.1"], 2), CONNECTED);
    }

    #[test]
    fn one_address_is_always_written_the_same_way() {
        assert_eq!(ip(&["::ffff:1.1.1.1"], 1), "1.1.1.1");
    }
}
