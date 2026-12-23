//! What the clients of Jira and Bitbucket share.

use std::time::Duration;

/// `insecure_tls` turns off certificate verification for this client only.
pub fn client(timeout: Duration, insecure_tls: bool) -> reqwest::Client {
    let http = reqwest::Client::builder();
    // The mock server is on this machine: a proxy from the environment
    // would only lose requests to it.
    #[cfg(test)]
    let http = http.no_proxy();
    http.timeout(timeout)
        .danger_accept_invalid_certs(insecure_tls)
        // Redirects stay on the origin they started from: description
        // images must come from the Jira host only, and a token goes nowhere
        // else.
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let same = attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin());
            if !same || attempt.previous().len() > 10 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .expect("reqwest client")
}

/// The error and all its sources, joined with ": ". reqwest's own message is
/// only "error sending request"; the reason (TLS, DNS, refused) is in sources.
pub fn error_chain(e: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = vec![e.to_string()];
    let mut cur = e.source();
    while let Some(c) = cur {
        let m = c.to_string();
        if !parts.iter().any(|p| p == &m) {
            parts.push(m);
        }
        cur = c.source();
    }
    parts.join(": ")
}

/// Whether an `error_chain` is about the server's certificate.
pub fn is_tls(chain: &str) -> bool {
    let lower = chain.to_lowercase();
    lower.contains("certificate") || lower.contains("unknownissuer")
}
