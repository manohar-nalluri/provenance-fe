// ADR: Sam-ADR-002
/// Reads every remote URL from the text of a `.git/config` file.
///
/// Args:
///     config_text: The full contents of the config file.
///
/// Returns:
///     The `url` values under `[remote "..."]` sections, in file order.
pub fn parse_remote_urls(config_text: &str) -> Vec<String> {
    let mut in_remote_section = false;
    let mut urls = Vec::new();
    for line in config_text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_remote_section = line.ends_with(']')
                && line
                    .get(..8)
                    .is_some_and(|head| head.eq_ignore_ascii_case("[remote "));
        } else if in_remote_section
            && !line.starts_with('#')
            && !line.starts_with(';')
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let value = clean_value(value);
            if !value.is_empty() {
                urls.push(value.to_owned());
            }
        }
    }
    urls
}

/// Drops a trailing ` # comment` or ` ; comment` and surrounding double quotes.
fn clean_value(raw: &str) -> &str {
    let without_comment = [" #", " ;", "\t#", "\t;"]
        .iter()
        .filter_map(|marker| raw.find(marker))
        .min()
        .map_or(raw, |end| &raw[..end]);
    let trimmed = without_comment.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
}

/// Removes `user:password@` or `token@` from a URL so it is safe to display.
/// A bare user on an `ssh://` URL (for example `git@`) is not a secret and is
/// kept. SCP-style (`git@host:path`) and plain paths are returned unchanged.
pub fn redact_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return url.to_owned();
    };
    if scheme.eq_ignore_ascii_case("ssh") && !userinfo.contains(':') {
        return url.to_owned();
    }
    format!("{scheme}://{host}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_remote_urls_should_return_every_remote_url() {
        let text = "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:org/a.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[remote \"upstream\"]\n\turl = https://github.com/up/a.git\n";
        assert_eq!(
            parse_remote_urls(text),
            ["git@github.com:org/a.git", "https://github.com/up/a.git"]
        );
    }

    #[test]
    fn parse_remote_urls_should_ignore_comments_and_non_remote_sections() {
        let text = "[branch \"main\"]\n\turl = not-a-remote\n[remote \"origin\"]\n\t# url = commented\n\t; url = commented\n\turl = https://h/x.git\n";
        assert_eq!(parse_remote_urls(text), ["https://h/x.git"]);
    }

    #[test]
    fn parse_remote_urls_should_return_nothing_when_no_remote() {
        assert!(parse_remote_urls("[core]\n\tbare = false\n").is_empty());
        assert!(parse_remote_urls("").is_empty());
    }

    #[test]
    fn parse_remote_urls_should_tolerate_malformed_lines() {
        let text =
            "garbage\n[remote \"origin\"\n[remote \"ok\"]\nurl=\nurl =   https://h/y.git  \n=\n";
        assert_eq!(parse_remote_urls(text), ["https://h/y.git"]);
    }

    #[test]
    fn redact_credentials_should_strip_user_and_token() {
        assert_eq!(
            redact_credentials("https://user:token@host.com/x.git"),
            "https://host.com/x.git"
        );
        assert_eq!(
            redact_credentials("https://token@host.com/x.git"),
            "https://host.com/x.git"
        );
    }

    #[test]
    fn redact_credentials_should_leave_scp_style_urls_unchanged() {
        assert_eq!(
            redact_credentials("git@github.com:org/repo.git"),
            "git@github.com:org/repo.git"
        );
    }

    #[test]
    fn redact_credentials_should_leave_plain_urls_unchanged() {
        assert_eq!(
            redact_credentials("https://host.com/x.git"),
            "https://host.com/x.git"
        );
        assert_eq!(
            redact_credentials("/local/path/repo.git"),
            "/local/path/repo.git"
        );
    }

    #[test]
    fn redact_credentials_should_keep_a_plain_ssh_user() {
        assert_eq!(
            redact_credentials("ssh://git@host.com/x.git"),
            "ssh://git@host.com/x.git"
        );
    }

    #[test]
    fn redact_credentials_should_strip_a_password_on_ssh() {
        assert_eq!(
            redact_credentials("ssh://git:pw@host.com/x.git"),
            "ssh://host.com/x.git"
        );
    }

    #[test]
    fn parse_remote_urls_should_match_section_and_key_case_insensitively() {
        let text = "[Remote \"origin\"]\n\tURL = https://h/x.git\n";
        assert_eq!(parse_remote_urls(text), ["https://h/x.git"]);
    }

    #[test]
    fn parse_remote_urls_should_drop_trailing_comments_and_quotes() {
        let text = "[remote \"a\"]\n\turl = https://h/a.git # mirror\n[remote \"b\"]\n\turl = \"https://h/b.git\"\n[remote \"c\"]\n\turl = https://h/c#frag\n";
        assert_eq!(
            parse_remote_urls(text),
            ["https://h/a.git", "https://h/b.git", "https://h/c#frag"]
        );
    }
}
