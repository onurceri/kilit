//! Services that people often need a key for. To add one, add it to `ALL`, and
//! its logo to `icons` if the brand's rules allow that (see the README there).
//!
//! A provider belongs here if its API takes the key in a header. The links are
//! built in on purpose: one supplied by an agent could be phishing.

use kilit_protocol::{PendingItem, host_covers};

#[derive(Debug, PartialEq)]
pub struct Provider {
    /// What people type: `add fal`.
    pub id: &'static str,
    pub name: &'static str,
    /// The variable that the provider's own libraries read.
    pub key: &'static str,
    pub hosts: Hosts,
    /// The headers that its API reads the key from. It goes into no others.
    pub headers: &'static [&'static str],
    /// Where to create a key.
    pub page: &'static str,
    /// How the provider's keys start, if that says something.
    pub starts: &'static [&'static str],
    /// An SVG in one colour.
    pub logo: Option<&'static str>,
}

#[derive(Debug, PartialEq)]
pub enum Hosts {
    /// The domain that belongs to the provider, and where its key is sent.
    Shared(&'static str, &'static [&'static str]),
    /// Every customer has a host of their own under this domain, so a key must
    /// not be allowed on all of it. With an example.
    Own(&'static str, &'static str),
}

use Hosts::{Own, Shared};

pub const ALL: &[Provider] = &[
    Provider {
        id: "anthropic",
        name: "Anthropic",
        key: "ANTHROPIC_API_KEY",
        hosts: Shared("anthropic.com", &["api.anthropic.com"]),
        headers: &["x-api-key", "authorization"],
        page: "https://platform.claude.com/settings/keys",
        starts: &["sk-ant-"],
        logo: None,
    },
    Provider {
        id: "cloudflare",
        name: "Cloudflare",
        key: "CLOUDFLARE_API_TOKEN",
        hosts: Shared("cloudflare.com", &["api.cloudflare.com"]),
        headers: &["authorization"],
        page: "https://dash.cloudflare.com/profile/api-tokens",
        starts: &[],
        logo: None,
    },
    Provider {
        id: "elevenlabs",
        name: "ElevenLabs",
        key: "ELEVENLABS_API_KEY",
        hosts: Shared("elevenlabs.io", &["api.elevenlabs.io"]),
        headers: &["xi-api-key"],
        page: "https://elevenlabs.io/app/developers/api-keys",
        starts: &[],
        logo: Some(include_str!("../icons/elevenlabs.svg")),
    },
    Provider {
        id: "fal",
        name: "fal",
        key: "FAL_KEY",
        hosts: Shared("fal.run", &["*.fal.run"]),
        headers: &["authorization"],
        page: "https://fal.ai/dashboard/keys",
        starts: &[],
        logo: None,
    },
    Provider {
        id: "gemini",
        name: "Gemini",
        key: "GEMINI_API_KEY",
        hosts: Shared("generativelanguage.googleapis.com", &["generativelanguage.googleapis.com"]),
        headers: &["x-goog-api-key", "authorization"],
        page: "https://aistudio.google.com/apikey",
        starts: &["AIza"],
        logo: None,
    },
    Provider {
        id: "github",
        name: "GitHub",
        key: "GITHUB_TOKEN",
        hosts: Shared("api.github.com", &["api.github.com"]),
        headers: &["authorization"],
        page: "https://github.com/settings/personal-access-tokens",
        starts: &["github_pat_", "ghp_", "gho_"],
        logo: Some(include_str!("../icons/github.svg")),
    },
    Provider {
        id: "groq",
        name: "Groq",
        key: "GROQ_API_KEY",
        hosts: Shared("groq.com", &["api.groq.com"]),
        headers: &["authorization"],
        page: "https://console.groq.com/keys",
        starts: &["gsk_"],
        logo: None,
    },
    Provider {
        id: "huggingface",
        name: "Hugging Face",
        key: "HF_TOKEN",
        hosts: Shared("huggingface.co", &["huggingface.co", "router.huggingface.co"]),
        headers: &["authorization"],
        page: "https://huggingface.co/settings/tokens",
        starts: &["hf_"],
        logo: Some(include_str!("../icons/huggingface.svg")),
    },
    Provider {
        id: "openai",
        name: "OpenAI",
        key: "OPENAI_API_KEY",
        hosts: Shared("openai.com", &["api.openai.com"]),
        headers: &["authorization"],
        page: "https://platform.openai.com/api-keys",
        starts: &["sk-proj-", "sk-svcacct-", "sk-admin-"],
        logo: None,
    },
    Provider {
        id: "openrouter",
        name: "OpenRouter",
        key: "OPENROUTER_API_KEY",
        hosts: Shared("openrouter.ai", &["openrouter.ai"]),
        headers: &["authorization"],
        page: "https://openrouter.ai/settings/keys",
        starts: &["sk-or-"],
        logo: None,
    },
    Provider {
        id: "replicate",
        name: "Replicate",
        key: "REPLICATE_API_TOKEN",
        hosts: Shared("replicate.com", &["api.replicate.com"]),
        headers: &["authorization"],
        page: "https://replicate.com/account/api-tokens",
        starts: &["r8_"],
        logo: None,
    },
    Provider {
        id: "resend",
        name: "Resend",
        key: "RESEND_API_KEY",
        hosts: Shared("resend.com", &["api.resend.com"]),
        headers: &["authorization"],
        page: "https://resend.com/api-keys",
        starts: &["re_"],
        logo: Some(include_str!("../icons/resend.svg")),
    },
    Provider {
        id: "stripe",
        name: "Stripe",
        key: "STRIPE_SECRET_KEY",
        hosts: Shared("stripe.com", &["api.stripe.com"]),
        headers: &["authorization"],
        page: "https://dashboard.stripe.com/apikeys",
        starts: &["sk_live_", "sk_test_", "rk_live_", "rk_test_"],
        logo: None,
    },
    Provider {
        id: "supabase",
        name: "Supabase",
        key: "SUPABASE_SECRET_KEY",
        hosts: Own("supabase.co", "your-project.supabase.co"),
        headers: &["apikey", "authorization"],
        page: "https://supabase.com/dashboard/project/_/settings/api-keys",
        starts: &["sb_secret_"],
        logo: None,
    },
    Provider {
        id: "upstash",
        name: "Upstash",
        key: "UPSTASH_REDIS_REST_TOKEN",
        hosts: Own("upstash.io", "your-database.upstash.io"),
        headers: &["authorization"],
        page: "https://console.upstash.com/redis",
        starts: &[],
        logo: Some(include_str!("../icons/upstash.svg")),
    },
    Provider {
        id: "vercel",
        name: "Vercel",
        key: "VERCEL_TOKEN",
        hosts: Shared("api.vercel.com", &["api.vercel.com"]),
        headers: &["authorization"],
        page: "https://vercel.com/account/settings/tokens",
        starts: &[],
        logo: Some(include_str!("../icons/vercel.svg")),
    },
];

impl Provider {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        ALL.iter().find(|p| p.id == id)
    }

    fn domain(&self) -> &'static str {
        match self.hosts {
            Shared(domain, _) | Own(domain, _) => domain,
        }
    }

    /// The provider that all of these hosts belong to. Never by the name of a
    /// key, which the agent chooses.
    pub fn of_hosts(hosts: &[String]) -> Option<&'static Self> {
        let on = |p: &Self, host: &str| host_covers(&format!("*.{}", p.domain()), host);
        let first = hosts.first()?;
        ALL.iter().find(|p| on(p, first)).filter(|p| hosts.iter().all(|h| on(p, h)))
    }
}

/// Whether strangers can have hosts that a pattern covers, as with `*.vercel.app`.
pub fn covers_strangers(pattern: &str) -> bool {
    // Not in the public list, although every customer has a host there.
    const MORE: [&str; 4] = ["atlassian.net", "auth0.com", "okta.com", "zendesk.com"];
    let Some(base) = pattern.strip_prefix("*.") else { return false };
    let own = ALL.iter().filter(|p| matches!(p.hosts, Own(..))).map(Provider::domain);
    let list = include_str!("shared_domains.txt").lines().filter(|l| !l.starts_with("//"));
    // Under `*.run.app` in the list, strangers have hosts below every single name.
    let below = base.split_once('.').map(|(_, rest)| rest);
    list.chain(MORE).chain(own).any(|shared| match shared.strip_prefix("*.") {
        Some(parent) => host_covers(pattern, parent) || below == Some(parent),
        None => host_covers(pattern, shared) || shared == base,
    })
}

/// The same for a request, which can also be for a key that is already saved.
pub fn concern_about(item: &PendingItem, value: &str) -> Option<String> {
    if item.unfamiliar.is_empty() {
        return concern(if item.saved { "" } else { value }, &item.hosts);
    }
    let new = item.unfamiliar.join(", ");
    match Provider::of_hosts(&item.known) {
        // Customers of the same provider still are strangers to each other.
        Some(p) if Provider::of_hosts(&item.unfamiliar) == Some(p) && matches!(p.hosts, Shared(..)) => None,
        Some(Provider { name, hosts: Shared(..), .. }) => {
            Some(format!("This is a key for {name}, but {new} does not belong to {name}."))
        }
        _ => Some(format!("So far this key was only for {}. {new} is new.", item.known.join(", "))),
    }
}

/// What looks wrong about sending a key to these hosts, for the human to read.
/// `value` is empty until they typed it.
pub fn concern(value: &str, hosts: &[String]) -> Option<String> {
    let whole = |p: &&Provider| match p.hosts {
        Own(domain, _) => hosts.iter().any(|h| h.strip_prefix("*.") == Some(domain)),
        Shared(..) => false,
    };
    if let Some(p) = ALL.iter().find(whole) {
        return Some(format!("*.{} covers every {} customer. Use only your own address.", p.domain(), p.name));
    }
    let value = value.trim();
    let from = ALL.iter().find(|p| p.starts.iter().any(|s| value.starts_with(s)))?;
    match Provider::of_hosts(hosts) {
        Some(to) if to == from => None,
        _ => Some(format!("This looks like a key from {}, but it would go to {}.", from.name, hosts.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kilit_protocol::{valid_host, valid_name};

    fn hosts(hosts: &[&str]) -> Vec<String> {
        hosts.iter().map(|h| h.to_string()).collect()
    }

    #[test]
    fn every_provider_is_complete() {
        for (i, p) in ALL.iter().enumerate() {
            assert!(i == 0 || ALL[i - 1].id < p.id, "{} is not in order", p.id);
            assert!(valid_name(p.key) && p.page.starts_with("https://"), "{}", p.id);
            let own = match p.hosts {
                Shared(_, hosts) => hosts.to_vec(),
                Own(_, example) => vec![example],
            };
            assert!(!own.is_empty() && own.iter().all(|h| valid_host(h)), "{}", p.id);
            assert_eq!(Provider::of_hosts(&hosts(&own)), Some(p));
            if let Some(logo) = p.logo {
                assert!(logo.contains(r#"viewBox="0 0 24 24""#) && logo.matches("<path").count() == 1, "{}", p.id);
            }
        }
    }

    #[test]
    fn patterns_that_cover_strangers() {
        for bad in [
            "vercel.app",
            "co.uk",
            "supabase.co",
            "upstash.io",
            "amazonaws.com",
            "compute.amazonaws.com",
            "okta.com",
            "us-west-2.compute.amazonaws.com",
            "a.run.app",
            "run.app",
            "x.kawasaki.jp",
        ] {
            assert!(covers_strangers(&format!("*.{bad}")), "{bad}");
        }
        for ok in ["*.fal.run", "*.openai.com", "*.me.vercel.app", "*.example.com", "me.vercel.app", "me.supabase.co"] {
            assert!(!covers_strangers(ok), "{ok}");
        }
        for p in ALL {
            if let Shared(_, hosts) = p.hosts {
                assert!(!hosts.iter().any(|h| covers_strangers(h)), "{}", p.id);
            }
            assert!(!p.headers.is_empty() && p.headers.iter().all(|h| *h == h.to_lowercase()), "{}", p.id);
        }
    }

    #[test]
    fn providers_are_known_by_their_hosts() {
        let id = |h: &[&str]| Provider::of_hosts(&hosts(h)).map(|p| p.id);
        assert_eq!(id(&["queue.fal.run", "fal.run"]), Some("fal"));
        for other in [&["evilfal.run"][..], &["fal.run.evil.com"], &["fal.run", "evil.com"], &[]] {
            assert_eq!(id(other), None, "{other:?}");
        }
    }

    #[test]
    fn concerns_about_requests() {
        let about = |known: &[&str], new: &str| {
            let item = PendingItem {
                id: 1,
                name: "KEY".into(),
                project: "/shop".into(),
                hosts: hosts(&[new]),
                requester: "agent".into(),
                saved: true,
                daily_limit: 1,
                run: false,
                replace: false,
                known: hosts(known),
                unfamiliar: hosts(&[new]),
            };
            concern_about(&item, "")
        };
        assert!(about(&["*.fal.run"], "evil.com").unwrap().contains("does not belong to fal"));
        assert!(about(&["me.supabase.co"], "other.supabase.co").unwrap().contains("only for me.supabase.co"));
        assert!(about(&["my.dev"], "evil.com").unwrap().contains("evil.com is new"));
        assert_eq!(about(&["huggingface.co"], "router.huggingface.co"), None);
    }

    #[test]
    fn concerns() {
        assert!(concern("ghp_abc", &hosts(&["api.openai.com"])).unwrap().contains("GitHub"));
        assert!(concern("sk-ant-abc", &hosts(&["my-proxy.dev"])).unwrap().contains("my-proxy.dev"));
        assert!(concern("", &hosts(&["*.supabase.co"])).unwrap().contains("every Supabase customer"));
        for (value, host) in
            [("ghp_abc", "api.github.com"), ("abc", "api.openai.com"), ("", "evil.com"), ("x", "me.upstash.io")]
        {
            assert_eq!(concern(value, &hosts(&[host])), None, "{value} {host}");
        }
    }
}
