// ADR: Sam-ADR-006

/// Splits a remote URL into its lowercase host and its path.
///
/// Handles `scheme://[user@]host[:port]/path` and scp-style `[user@]host:path`.
/// Returns `None` for local paths and empty input.
fn split_host_and_path(url: &str) -> Option<(String, &str)> {
    let (authority, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/').unwrap_or((rest, "")),
        None if url.starts_with(['/', '.']) => return None,
        None => url.split_once(':')?,
    };
    let host_and_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = match host_and_port.strip_prefix('[') {
        Some(bracketed) => &host_and_port[..=bracketed.find(']').map_or(0, |end| end + 1)],
        None => host_and_port.split(':').next().unwrap_or_default(),
    };
    if host.is_empty() || host.contains(['/', '~']) {
        return None;
    }
    Some((host.to_lowercase(), path))
}

/// Tells whether the remote URL points at a Bitbucket host.
///
/// Only the host is tested, so an owner or repository named after Bitbucket
/// on another host does not match.
///
/// Args:
///     url: A remote URL in https, ssh or scp-style form.
///
/// Returns:
///     `true` when the host contains `bitbucket`, ignoring case.
pub fn is_bitbucket_remote(url: &str) -> bool {
    split_host_and_path(url).is_some_and(|(host, _)| host.contains("bitbucket"))
}

/// Reduces a remote URL to `host/owner/repo` so that its ssh and https forms compare equal.
///
/// Scheme, user, port, a trailing slash, a trailing `.git` and the `scm/` prefix of
/// Bitbucket Server http(s) URLs are dropped and the
/// result is lowercase. Input that is not a remote URL is returned lowercase and trimmed.
///
/// Args:
///     url: A remote URL in https, ssh or scp-style form.
///
/// Returns:
///     The normalized `host/owner/repo` string.
pub fn normalize_remote_url(url: &str) -> String {
    let Some((host, path)) = split_host_and_path(url) else {
        return url.trim().to_lowercase();
    };
    let path = path.trim_matches('/').to_lowercase();
    let path = path.strip_suffix(".git").unwrap_or(&path);
    let lowercase_url = url.trim().to_lowercase();
    let is_http = lowercase_url.starts_with("http://") || lowercase_url.starts_with("https://");
    let path = match path.strip_prefix("scm/") {
        Some(rest) if is_http => rest,
        _ => path,
    };
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_bitbucket_remote_should_accept_scp_https_and_ssh_port_forms() {
        assert!(is_bitbucket_remote("git@bitbucket.org:acme/app.git"));
        assert!(is_bitbucket_remote(
            "https://user:tok@bitbucket.org/acme/app.git"
        ));
        assert!(is_bitbucket_remote(
            "ssh://git@bitbucket.example.com:7999/acme/app.git"
        ));
    }

    #[test]
    fn is_bitbucket_remote_should_ignore_case_in_host() {
        assert!(is_bitbucket_remote("https://BitBucket.ORG/acme/app.git"));
    }

    #[test]
    fn is_bitbucket_remote_should_reject_bitbucket_outside_host() {
        assert!(!is_bitbucket_remote(
            "https://github.com/acme/bitbucket-tools.git"
        ));
        assert!(!is_bitbucket_remote("git@gitlab.com:bitbucket/x.git"));
        assert!(!is_bitbucket_remote(
            "https://bitbucket@github.com/acme/app.git"
        ));
        assert!(!is_bitbucket_remote(
            "https://tok:bitbucket@github.com/acme/app.git"
        ));
    }

    #[test]
    fn is_bitbucket_remote_should_reject_empty_and_local_paths() {
        assert!(!is_bitbucket_remote(""));
        assert!(!is_bitbucket_remote("/srv/bitbucket/app.git"));
        assert!(!is_bitbucket_remote("../bitbucket/app"));
    }

    #[test]
    fn normalize_remote_url_should_map_ssh_and_https_to_same_value() {
        let expected = "bitbucket.org/acme/app";
        assert_eq!(
            normalize_remote_url("git@bitbucket.org:acme/app.git"),
            expected
        );
        assert_eq!(
            normalize_remote_url("https://user:tok@bitbucket.org/acme/app.git"),
            expected
        );
        assert_eq!(
            normalize_remote_url("https://bitbucket.org/acme/app/"),
            expected
        );
    }

    #[test]
    fn normalize_remote_url_should_drop_port_and_lowercase() {
        assert_eq!(
            normalize_remote_url("ssh://git@Bitbucket.Example.com:7999/Acme/App.git"),
            "bitbucket.example.com/acme/app"
        );
    }

    #[test]
    fn normalize_remote_url_should_handle_ssh_scheme_without_port() {
        assert_eq!(
            normalize_remote_url("ssh://git@bitbucket.org/acme/app.git"),
            "bitbucket.org/acme/app"
        );
    }

    #[test]
    fn normalize_remote_url_should_strip_scm_prefix_of_http_urls_only() {
        let ssh = normalize_remote_url("ssh://git@host.example.com:7999/acme/app.git");
        assert_eq!(
            normalize_remote_url("https://host.example.com/scm/acme/app.git"),
            ssh
        );
        assert_eq!(
            normalize_remote_url("http://host.example.com/scm/acme/app.git"),
            ssh
        );
        assert_eq!(
            normalize_remote_url("ssh://git@host.example.com/scm/acme/app.git"),
            "host.example.com/scm/acme/app"
        );
    }

    #[test]
    fn is_bitbucket_remote_should_reject_relative_and_home_paths_with_colon() {
        assert!(!is_bitbucket_remote("repos/bitbucket:x"));
        assert!(!is_bitbucket_remote("~/bitbucket:n"));
        assert!(!is_bitbucket_remote(":bitbucket"));
    }

    #[test]
    fn remote_functions_should_not_panic_on_ipv6_host() {
        assert!(!is_bitbucket_remote("ssh://git@[::1]/x"));
        assert_eq!(normalize_remote_url("ssh://git@[::1]/x"), "[::1]/x");
        assert_eq!(normalize_remote_url("ssh://git@[::1]:22/x.git"), "[::1]/x");
    }

    #[test]
    fn normalize_remote_url_should_not_add_trailing_slash_without_path() {
        assert_eq!(
            normalize_remote_url("https://bitbucket.org"),
            "bitbucket.org"
        );
        assert_eq!(
            normalize_remote_url("https://bitbucket.org/"),
            "bitbucket.org"
        );
    }

    #[test]
    fn normalize_remote_url_should_strip_git_suffix_case_insensitively() {
        assert_eq!(
            normalize_remote_url("https://bitbucket.org/Acme/App.GIT"),
            "bitbucket.org/acme/app"
        );
    }

    #[test]
    fn normalize_remote_url_should_handle_http_and_host_port() {
        assert_eq!(
            normalize_remote_url("http://bitbucket.org/acme/app.git"),
            "bitbucket.org/acme/app"
        );
        assert_eq!(
            normalize_remote_url("https://bitbucket.example.com:8443/acme/app.git"),
            "bitbucket.example.com/acme/app"
        );
    }

    #[test]
    fn normalize_remote_url_should_return_lowercase_trimmed_input_for_non_urls() {
        assert_eq!(normalize_remote_url(""), "");
        assert_eq!(normalize_remote_url("  /Srv/Repo.git "), "/srv/repo.git");
    }
}
