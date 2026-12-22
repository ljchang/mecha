//! What Chrome is told, on every wall and by both programs that run one:
//! the open browser here, and the vault's site sessions, which compile this
//! same file (`mecha-vault/src/site`), as the VM's image compiles `relay`
//! and `inside`. So it names nothing of this crate.

use serde_json::json;

/// The browser's own errands, switched off by managed policy.
///
/// A browser a model drives asks the network for what a page asks and
/// nothing else. Left alone, Chrome 158 asked for three things no page
/// did, each through the proxy to its maker: a connection to the default
/// search engine, a check of whether an assistant mode applies, and Safe
/// Browsing's key for real-time lookups, which send a prefix of each
/// address visited. Command-line features to stop each are renamed from
/// release to release; policy is the documented and stable way, and the
/// jail is what lets this process supply it. A test with a real browser
/// fails if anything is asked for that the page did not ask.
///
/// Safe Browsing off means no warning page for a known bad site. The
/// reader here is a model that would not heed one, and what protects the
/// owner from a bad page is the jail and the proxy.
pub(crate) fn policy() -> serde_json::Value {
    json!({
        "DefaultSearchProviderEnabled": false,
        "SearchSuggestEnabled": false,
        "SafeBrowsingProtectionLevel": 0,
        "BrowserNetworkTimeQueriesEnabled": false,
        "ComponentUpdatesEnabled": false,
        "MetricsReportingEnabled": false,
        "UrlKeyedAnonymizedDataCollectionEnabled": false,
        "DomainReliabilityAllowed": false,
        "NetworkPredictionOptions": 2,
        "AlternateErrorPagesEnabled": false,
        "BackgroundModeEnabled": false,
        "SyncDisabled": true,
        "BrowserSignin": 0,
        "TranslateEnabled": false,
        "SpellCheckServiceEnabled": false,
        "PasswordManagerEnabled": false,
        "AutofillAddressEnabled": false,
        "AutofillCreditCardEnabled": false,
        "GenAiDefaultSettings": 2,
        "PrivacySandboxAdTopicsEnabled": false,
        "PrivacySandboxSiteEnabledAdsEnabled": false,
        "PrivacySandboxAdMeasurementEnabled": false,
        "PrivacySandboxPromptEnabled": false,
        "PromotionalTabsEnabled": false,
        "DefaultBrowserSettingEnabled": false,
    })
}

/// Chrome's flags. Pure, so a test can read them. `no_sandbox` drops
/// Chromium's own sandbox, which only bwrap's jail does (the module note);
/// a Mac's VM never does (`BROWSER-DESIGN.md` §12.3).
pub(crate) fn browser_args(port: u16, profile: &str, no_sandbox: bool) -> Vec<String> {
    no_sandbox
        .then_some("--no-sandbox")
        .into_iter()
        .chain([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--mute-audio",
            "--window-size=1280,900",
            // Chrome resolves nothing: a name goes to the proxy as a name. The
            // one exclusion is the proxy's own address, which the rule would
            // otherwise fail too, leaving no way out at all. In the jail that
            // address is a loopback with only the relay on it.
            "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1",
            // Loopback is proxied too. Chrome does not proxy it unless told.
            "--proxy-bypass-list=<-loopback>",
            // A page can open a peer connection to a bare address over UDP,
            // with no name to resolve and no proxy in the path.
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--disable-quic",
            // Chrome for Testing asks Google's autofill service about every
            // form a page has, and no policy stops it (`BROWSER-DESIGN.md`
            // §12.4). Harmless where it is not asked.
            "--disable-features=AutofillServerCommunication",
            "--remote-debugging-pipe",
        ])
        .map(|s| s.to_string())
        .chain([
            format!("--user-data-dir={profile}"),
            format!("--proxy-server=http://127.0.0.1:{port}"),
            "about:blank".to_string(),
        ])
        .collect()
}
