//! Extension IDs allowed to talk to the engine. The browser already enforces
//! `allowed_origins` / `allowed_extensions` from the host manifest; this is a second check.

/// Chromium store IDs (Chrome Web Store, Edge Add-ons, …) are known only after
/// publication; they are injected at build time: `EASYTOOLS_CHROMIUM_IDS=id1,id2`.
const CHROMIUM_RELEASE: Option<&str> = option_env!("EASYTOOLS_CHROMIUM_IDS");
/// Derived from `apps/extension/keys/dev-public.b64` (unpacked dev build).
const CHROMIUM_DEV: &[&str] = &["clhbfjjfgmmaalichhjoflkjhddpibdc"];

const GECKO_RELEASE: &[&str] = &["easytools@easytools.app"];
const GECKO_DEV: &[&str] = &["easytools-dev@easytools.app"];

fn dev_allowed() -> bool {
    cfg!(debug_assertions) || cfg!(feature = "dev-ids")
}

/// Every Chromium ID this build accepts (for the host manifest's `allowed_origins`).
pub fn chromium_ids() -> Vec<String> {
    let mut v: Vec<String> = CHROMIUM_RELEASE
        .map(|l| {
            l.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| chromium_allowed(x))
                .collect()
        })
        .unwrap_or_default();
    if dev_allowed() {
        v.extend(CHROMIUM_DEV.iter().map(|s| s.to_string()));
    }
    v
}

pub fn gecko_ids() -> Vec<String> {
    let mut v: Vec<String> = GECKO_RELEASE.iter().map(|s| s.to_string()).collect();
    if dev_allowed() {
        v.extend(GECKO_DEV.iter().map(|s| s.to_string()));
    }
    v
}

pub fn chromium_allowed(id: &str) -> bool {
    let valid = id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b));
    valid
        && (CHROMIUM_RELEASE
            .map(|l| l.split(',').any(|x| x.trim() == id))
            .unwrap_or(false)
            || (dev_allowed() && CHROMIUM_DEV.contains(&id)))
}

pub fn gecko_allowed(id: &str) -> bool {
    GECKO_RELEASE.contains(&id) || (dev_allowed() && GECKO_DEV.contains(&id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(chromium_allowed("clhbfjjfgmmaalichhjoflkjhddpibdc"));
        assert!(!chromium_allowed("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(!chromium_allowed("clhbfjjfgmmaalichhjoflkjhddpibdz"));
        assert!(gecko_allowed("easytools@easytools.app"));
        assert!(!gecko_allowed("evil@example.com"));
    }
}
