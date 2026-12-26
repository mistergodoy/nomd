//! The HTTP client of the calls to a model's API: Jev's, for the judges
//! (`judge/jev.rs`), and Anthropic's, for `nomd calibrate`.

/// The client for the API at `url`. An answer of any status comes back as one,
/// for the caller to read what it says. One on this machine is called without
/// the environment's proxy ([`local`]).
pub(crate) fn agent(url: &str) -> ureq::Agent {
    let mut config = ureq::Agent::config_builder().http_status_as_error(false);
    if local(url) {
        config = config.proxy(None);
    }
    config.build().into()
}

/// Whether `url` is on this machine. The proxy ureq takes from the
/// environment (`HTTP_PROXY`, `ALL_PROXY`) does not reach it: the call would
/// go to the proxy's own loopback (#393).
fn local(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let host = uri.host().unwrap_or_default();
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_endpoint_on_this_machine_is_local() {
        for url in [
            "http://127.0.0.1:8080/v1",
            "http://localhost/v1",
            "http://[::1]:80/v1",
        ] {
            assert!(local(url), "{url}");
        }
        for url in [
            "https://api.typesafe.ai/v1/systemone",
            "http://127.0.0.1.example.com/",
            "http://10.0.0.1/",
            "no url",
        ] {
            assert!(!local(url), "{url}");
        }
    }
}
