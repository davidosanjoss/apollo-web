use reqwest::Url;
use std::{collections::HashMap, fs::File, io::Read};

const MAX_BYTES: usize = 256 * 1024;
const MAX_RULES: usize = 4096;

#[derive(Default)]
pub(crate) struct Blocklist {
    rules: HashMap<String, Vec<String>>,
}

impl Blocklist {
    pub(crate) fn from_env() -> Result<Self, String> {
        let Some(path) = std::env::var_os("APOLLO_BLOCKLIST") else {
            return Ok(Self::default());
        };
        let load = || -> Result<Self, String> {
            let mut bytes = Vec::new();
            File::open(path)
                .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|error| error.to_string())?;
            if bytes.len() > MAX_BYTES {
                return Err("O arquivo excede 256 KiB.".into());
            }
            Self::parse(std::str::from_utf8(&bytes).map_err(|_| "O arquivo deve usar UTF-8.")?)
        };
        load().map_err(|error| format!("APOLLO_BLOCKLIST: {error}"))
    }

    pub(super) fn parse(contents: &str) -> Result<Self, String> {
        let mut list = Self::default();
        let mut count = 0;
        for (index, line) in contents.lines().enumerate() {
            let rule = line.split('#').next().unwrap_or_default().trim();
            if rule.is_empty() {
                continue;
            }
            count += 1;
            if count > MAX_RULES {
                return Err("A lista excede 4096 regras.".into());
            }
            let (host, path) = rule.split_at(rule.find('/').unwrap_or(rule.len()));
            let err = || {
                format!(
                    "Regra inválida na linha {}. Use domínio[/caminho].",
                    index + 1
                )
            };
            let url = Url::parse(&format!("https://{rule}")).map_err(|_| err())?;
            let name = url.host_str().ok_or_else(err)?.trim_end_matches('.');
            let valid_host = if let Some(ip) = host
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
            {
                ip.parse::<std::net::Ipv6Addr>().is_ok()
            } else {
                host.trim_end_matches('.').eq_ignore_ascii_case(name)
                    && !name.is_empty()
                    && name.split('.').all(|label| {
                        !label.is_empty()
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    })
            };
            if !valid_host
                || url.port().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || (!path.is_empty() && url.path() != path)
            {
                return Err(err());
            }
            list.rules.entry(name.into()).or_default().push(path.into());
        }
        Ok(list)
    }

    pub(super) fn check(&self, url: &Url) -> Result<(), String> {
        let Some(host) = url.host_str() else {
            return Ok(());
        };
        let domain = url.domain().is_some();
        let mut name = host.trim_end_matches('.');
        loop {
            if self.rules.get(name).is_some_and(|paths| {
                paths.iter().any(|prefix| {
                    prefix.is_empty()
                        || url.path() == prefix
                        || url
                            .path()
                            .strip_prefix(prefix.as_str())
                            .is_some_and(|suffix| prefix.ends_with('/') || suffix.starts_with('/'))
                })
            }) {
                return Err(format!("Requisição bloqueada pela lista local ({host})."));
            }
            let Some((_, parent)) = name.split_once('.').filter(|_| domain) else {
                break;
            };
            name = parent;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_domains_and_path_components() {
        let list = Blocklist::parse(
            "# lista\nTRACKER.example. # notas\nsite.example/collect\n[::1]/log\n",
        )
        .unwrap();
        for blocked in [
            "https://tracker.example./",
            "https://cdn.tracker.example/",
            "https://site.example/collect?key=abc",
            "https://assets.site.example/collect/pixel",
            "http://[::1]:8080/log",
        ] {
            assert!(
                list.check(&Url::parse(blocked).unwrap()).is_err(),
                "{blocked}"
            );
        }
        for allowed in [
            "https://nottracker.example/",
            "https://tracker.example.other/",
            "https://site.example/collection",
            "https://site.example/Collect",
            "https://site.example/",
        ] {
            assert!(
                list.check(&Url::parse(allowed).unwrap()).is_ok(),
                "{allowed}"
            );
        }
    }

    #[test]
    fn rejects_unsupported_syntax_with_line_number() {
        for rule in [
            "*.example",
            "https://example.com",
            "example.com:443",
            "user@example.com",
            "example.com/path?key=x",
            "example.com/a/../b",
            "[::1]:443",
            "exa mple.com",
        ] {
            let error = Blocklist::parse(&format!("# comment\n{rule}"))
                .err()
                .unwrap();
            assert!(error.contains("linha 2"), "{rule}: {error}");
        }
        assert!(Blocklist::parse(&"example.com\n".repeat(MAX_RULES + 1)).is_err());
    }
}
