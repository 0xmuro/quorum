// SPDX-License-Identifier: AGPL-3.0-only
//! Security headers of every response.

use axum::http::{HeaderName, HeaderValue, header};
use tower_http::set_header::SetResponseHeaderLayer;

/// The style attribute SvelteKit writes for its page-change announcer (`root.svelte`), allowed by
/// hash alone. `apps/web/src/lib/policy.test.ts` computes it from the installed SvelteKit, so an
/// upgrade fails a test. `concat!` takes only literals, so the policy repeats it and a test keeps
/// them equal.
#[cfg(test)]
const ANNOUNCER_STYLE_HASH: &str = "'sha256-S8qMpvofolR8Mpjy4kQvEm7m1q8clzU4dfDH0AmvZjo='";

/// Default policy: same origin only. The start script is a file (`externalize-boot.mjs`), so
/// nothing is inline; WebAssembly compilation is allowed; worker URLs and template HTML go through
/// the two Trusted Types policies of the page and Svelte, and no others may be created.
const DEFAULT_CSP: &str = concat!(
    "default-src 'none'; ",
    "script-src 'self' 'wasm-unsafe-eval'; ",
    "style-src 'self'; ",
    "style-src-attr 'unsafe-hashes' 'sha256-S8qMpvofolR8Mpjy4kQvEm7m1q8clzU4dfDH0AmvZjo='; ",
    "img-src 'self'; ",
    "media-src 'self'; ",
    "font-src 'self'; ",
    "connect-src 'self'; ",
    "worker-src 'self'; ",
    "manifest-src 'self'; ",
    "base-uri 'none'; ",
    "form-action 'none'; ",
    "object-src 'none'; ",
    "frame-ancestors 'none'; ",
    "trusted-types quorum-scripts svelte-trusted-html; ",
    "require-trusted-types-for 'script'",
);

/// The client's Content-Security-Policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Csp(HeaderValue);

/// Not a valid header value (control or non-ASCII characters).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the content security policy is not a valid header value")]
pub struct InvalidCsp;

impl Default for Csp {
    fn default() -> Self {
        Self(HeaderValue::from_static(DEFAULT_CSP))
    }
}

impl Csp {
    /// A deployment's own policy, for example the default plus hashes.
    ///
    /// # Errors
    ///
    /// [`InvalidCsp`].
    pub fn new(policy: &str) -> Result<Self, InvalidCsp> {
        HeaderValue::from_str(policy).map(Self).map_err(|_| InvalidCsp)
    }

    /// Header value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.to_str().unwrap_or_default()
    }
}

fn fixed(name: HeaderName, value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value))
}

/// One layer per header, overriding handler values.
pub(crate) fn layers(csp: &Csp) -> Vec<SetResponseHeaderLayer<HeaderValue>> {
    vec![
        SetResponseHeaderLayer::overriding(header::CONTENT_SECURITY_POLICY, csp.0.clone()),
        fixed(HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
        fixed(HeaderName::from_static("cross-origin-embedder-policy"), "require-corp"),
        fixed(HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
        fixed(header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        fixed(header::REFERRER_POLICY, "no-referrer"),
        fixed(
            HeaderName::from_static("permissions-policy"),
            "camera=(self), microphone=(self), display-capture=(self), geolocation=(), payment=()",
        ),
        fixed(header::STRICT_TRANSPORT_SECURITY, "max-age=63072000; includeSubDomains"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Directives of the default policy with sources.
    fn directives() -> Vec<(String, Vec<String>)> {
        Csp::default()
            .as_str()
            .split(';')
            .map(|directive| {
                let mut words = directive.split_whitespace().map(str::to_owned);
                (words.next().unwrap_or_default(), words.collect())
            })
            .collect()
    }

    #[test]
    fn the_default_policy_has_no_unsafe_inline_and_no_wildcard() {
        let csp = Csp::default();
        assert!(!csp.as_str().contains("'unsafe-inline'"));
        assert!(!csp.as_str().contains("'unsafe-eval'"));
        assert!(!csp.as_str().contains(" *"));
        assert!(csp.as_str().starts_with("default-src 'none'"));
        assert!(csp.as_str().contains("frame-ancestors 'none'"));
    }

    #[test]
    fn nothing_comes_from_anywhere_but_the_page_itself() {
        // The call needs no `blob:`, `data:` or wildcard sources: each is same origin, a keyword or
        // a hash.
        for (name, sources) in directives() {
            for source in sources {
                let own = matches!(
                    source.as_str(),
                    "'self'" | "'none'" | "'wasm-unsafe-eval'" | "'unsafe-hashes'" | "'script'"
                );
                let hash = source.starts_with("'sha256-");
                let policy_name = name == "trusted-types";
                assert!(own || hash || policy_name, "{name} allows {source}");
            }
        }
    }

    #[test]
    fn the_only_inline_allowance_is_the_hash_of_one_style_attribute() {
        let all = directives();
        let sources = |wanted: &str| -> Vec<String> {
            all.iter().find(|(name, _)| name == wanted).map(|(_, s)| s.clone()).unwrap_or_default()
        };
        assert_eq!(sources("style-src-attr"), ["'unsafe-hashes'", ANNOUNCER_STYLE_HASH]);
        // No inline script, by hash or otherwise.
        assert_eq!(sources("script-src"), ["'self'", "'wasm-unsafe-eval'"]);
        assert_eq!(sources("style-src"), ["'self'"]);
    }

    #[test]
    fn strings_do_not_become_scripts_and_only_two_policies_may_exist() {
        let all = directives();
        let find =
            |wanted: &str| all.iter().find(|(name, _)| name == wanted).map(|(_, s)| s.clone());
        assert_eq!(find("require-trusted-types-for"), Some(vec!["'script'".to_owned()]));
        assert_eq!(
            find("trusted-types"),
            Some(vec!["quorum-scripts".to_owned(), "svelte-trusted-html".to_owned()])
        );
    }

    #[test]
    fn a_policy_that_cannot_be_a_header_is_refused() {
        assert_eq!(Csp::new("default-src 'none'\r\nX-Evil: 1"), Err(InvalidCsp));
        assert!(Csp::new("default-src 'none'").is_ok());
    }

    #[test]
    fn builds_every_layer() {
        assert_eq!(layers(&Csp::default()).len(), 8);
    }
}
