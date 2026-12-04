//! Brave-style ad and tracker blocking for the embedded browser.
//!
//! On Windows the WebView2 request pipeline is filtered directly, so blocked
//! requests never reach the network. Every platform also receives a cosmetic
//! filter that hides common ad slots and sponsored widgets.
//!
//! Blocklists are inspired by EasyList, EasyPrivacy, and Brave's built-in filters.

/// Cosmetic filter injected after each page load. It is intentionally
/// conservative and idempotent, and it never touches page scripts.
pub const COSMETIC_SCRIPT: &str = r##"
(function () {
  if (window.__dmAdblock) return;
  window.__dmAdblock = true;

  var selectors = [
    /* Google Ads */
    'ins.adsbygoogle',
    '.adsbygoogle',
    '[id^="google_ads"]',
    '[id^="div-gpt-ad"]',
    '[data-ad-slot]',
    '[data-ad-client]',
    'iframe[src*="doubleclick.net"]',
    'iframe[src*="googlesyndication.com"]',
    'iframe[src*="adservice.google"]',
    'iframe[src*="googletagmanager.com"]',
    'iframe[src*="google-analytics.com"]',

    /* Common ad patterns */
    '[class*="ad-banner"]',
    '[class*="advert"]',
    '[id*="advert"]',
    '[class*="sponsored"]',
    '[id*="sponsored"]',
    '[class*="taboola"]',
    '[id*="taboola"]',
    '[class*="outbrain"]',
    '[id*="outbrain"]',
    '[class*="ad-"]:not([class*="ad-dress"]):not([class*="ad-min"]):not([class*="ad-vice"])',
    '[id*="ad-"]:not([id*="address"]):not([id*="admin"]):not([id*="advanced"])',

    /* Ad networks & widgets */
    '#carbonads',
    '.ad-container',
    '.ad-slot',
    '.ad-wrapper',
    '.ad-unit',
    '.ad-placeholder',
    '.ad-area',
    '.ad-box',
    '.ad-frame',
    '.ad-inner',
    '.ad-label',
    '.ad-space',
    '.advert-box',
    '.advertisement',
    '.affiliate-ads',
    '.banner-ad',
    '.bottom-ad',
    '.content-ad',
    '.dfp-ad',
    '.google-ad',
    '.header-ad',
    '.in-article-ad',
    '.in-content-ad',
    '.leaderboard-ad',
    '.mid-article-ad',
    '.native-ad',
    '.post-ad',
    '.sidebar-ad',
    '.skyscraper-ad',
    '.top-ad',

    /* Tracking/analytics iframes */
    'iframe[src*="facebook.com/plugins"]',
    'iframe[src*="facebook.net"]',
    'iframe[src*="platform.twitter.com"]',
    'iframe[src*="cdn.syndication"]',
    'iframe[src*="disqus.com"]',
    'iframe[src*="quantserve.com"]',
    'iframe[src*="scorecardresearch.com"]',

    /* Newsletter popups & overlays (optional - can be aggressive) */
    '[class*="newsletter-popup"]',
    '[id*="newsletter-popup"]',
    '[class*="email-capture"]',
    '[class*="subscribe-modal"]',
    '[class*="popup-overlay"]',
    '.modal-backdrop',

    /* Cookie consent banners (European sites) */
    '#cookie-banner',
    '#cookie-consent',
    '#cookie-notice',
    '.cookie-banner',
    '.cookie-consent',
    '.cookie-notice',
    '.gdpr-banner',
    '.gdpr-consent',
    '.cc-banner',
    '[class*="cookie-law"]',
    '[id*="cookie-law"]',

    /* Push notification prompts */
    '[class*="push-notification"]',
    '[id*="push-notification"]',
    '[class*="browser-push"]',

    /* Chat widgets that track */
    'iframe[src*="intercom.io"]',
    'iframe[src*="drift.com"]',
    'iframe[src*="zendesk.com"]',
    'iframe[src*="tawk.to"]',
    'iframe[src*="crisp.chat"]',
  ];

  var css = selectors.join(',') +
    '{display:none!important;visibility:hidden!important;height:0!important;min-height:0!important;opacity:0!important;pointer-events:none!important;}';

  function inject() {
    var root = document.head || document.documentElement;
    if (!root) return;
    // Remove any existing adblock styles first
    var existing = document.querySelectorAll('style[data-dm-adblock]');
    for (var i = 0; i < existing.length; i++) existing[i].remove();

    var style = document.createElement('style');
    style.setAttribute('data-dm-adblock', '');
    style.textContent = css;
    root.appendChild(style);
  }

  function clean() {
    var frames = document.querySelectorAll(
      'iframe[src*="doubleclick.net"],iframe[src*="googlesyndication.com"],iframe[src*="googletagmanager.com"],iframe[src*="google-analytics.com"],iframe[src*="facebook.com/plugins"],iframe[src*="facebook.net"],iframe[src*="platform.twitter.com"],iframe[src*="disqus.com"],iframe[src*="quantserve.com"],iframe[src*="scorecardresearch.com"],iframe[src*="intercom.io"],iframe[src*="drift.com"],iframe[src*="zendesk.com"],iframe[src*="tawk.to"],iframe[src*="crisp.chat"]'
    );
    for (var i = 0; i < frames.length; i += 1) frames[i].remove();
  }

  inject();
  try { clean(); } catch (_) {}
  try {
    new MutationObserver(function () {
      try { clean(); } catch (_) {}
      // Re-inject CSS if removed
      if (!document.querySelector('style[data-dm-adblock]')) inject();
    }).observe(document.documentElement, { childList: true, subtree: true });
  } catch (_) {}
})();
"##;

/// Hosts that serve advertising, tracking, or telemetry. Matching is
/// suffix-based, so `pagead2.googlesyndication.com` matches `googlesyndication.com`.
/// This list combines EasyList, EasyPrivacy, and Brave's built-in filter lists.
const BLOCKED_HOSTS: &[&str] = &[
    /* === Google/DoubleClick Ad Network === */
    "2mdn.net",
    "ad.doubleclick.net",
    "adclick.g.doubleclick.net",
    "adservices.google.com",
    "adservices.google.de",
    "adservice.google.com",
    "adservice.google.de",
    "googlesyndication.com",
    "pagead2.googlesyndication.com",
    "pagead46.l.doubleclick.net",
    "partnerad.l.doubleclick.net",
    "pubads.g.doubleclick.net",
    "securepubads.g.doubleclick.net",
    "static.doubleclick.net",
    "googleads.g.doubleclick.net",
    "googleads4.g.doubleclick.net",
    "googleads2.g.doubleclick.net",
    /* === Google Analytics/Tag Manager === */
    "google-analytics.com",
    "www.google-analytics.com",
    "ssl.google-analytics.com",
    "googletagmanager.com",
    "www.googletagmanager.com",
    "googletagservices.com",
    "tagmanager.google.com",
    /* === Facebook/Meta === */
    "connect.facebook.net",
    "facebook.net",
    "staticxx.facebook.com",
    "pixel.facebook.com",
    "www.facebook.com/tr",
    "facebook.com/plugins",
    /* === Major Ad Networks === */
    "adnxs.com",
    "adnxs.net",
    "cdn.adnxs.com",
    "ib.adnxs.com",
    "adsrvr.org",
    "ads-twitter.com",
    "analytics.twitter.com",
    "platform.twitter.com",
    "syndication.twitter.com",
    "cdn.syndication.twimg.com",
    /* === Amazon === */
    "amazon-adsystem.com",
    "c.amazon-adsystem.com",
    "z-na.amazon-adsystem.com",
    "adserver.adtech.de",
    /* === AppNexus/Xandr === */
    "adnxs.com",
    "cdn.adnxs.com",
    "ib.adnxs.com",
    "secure.adnxs.com",
    /* === Taboola/Outbrain (Content recommendation) === */
    "taboola.com",
    "cdn.taboola.com",
    "api.taboola.com",
    "trc.taboola.com",
    "outbrain.com",
    "widgets.outbrain.com",
    "pixel.outbrain.com",
    "outbrainimg.com",
    /* === Criteo === */
    "criteo.com",
    "criteo.net",
    "static.criteo.net",
    "cas.criteo.com",
    "dis.criteo.com",
    "rtax.criteo.com",
    /* === Other Major Networks === */
    "adform.net",
    "adform.dk",
    "adserver.adform.net",
    "adsafeprotected.com",
    "adsterra.com",
    "advertising.com",
    "adsymptotic.com",
    "agkn.com",
    "amplitude.com",
    "applovin.com",
    "bat.bing.com",
    "bluekai.com",
    "casalemedia.com",
    "chartboost.com",
    "clarity.ms",
    "clicktale.net",
    "demdex.net",
    "disqusads.com",
    "doubleclick.net",
    "doubleverify.com",
    "everesttech.net",
    "exelator.com",
    "fullstory.com",
    "fyber.com",
    "heapanalytics.com",
    "hotjar.com",
    "inmobi.com",
    "ironsrc.com",
    "krxd.net",
    "luckyorange.com",
    "mathtag.com",
    "mgid.com",
    "mixpanel.com",
    "moatads.com",
    "mopub.com",
    "mouseflow.com",
    "omtrdc.net",
    "openx.net",
    "optimizely.com",
    "popads.net",
    "propellerads.com",
    "pubmatic.com",
    "quantserve.com",
    "quantcount.com",
    "revcontent.com",
    "rlcdn.com",
    "rubiconproject.com",
    "scorecardresearch.com",
    "segment.com",
    "segment.io",
    "sharethrough.com",
    "smaato.net",
    "smartadserver.com",
    "spotxchange.com",
    "springserve.com",
    "static.ads-twitter.com",
    "supersonicads.com",
    "tapad.com",
    "teads.tv",
    "tremorhub.com",
    "triplelift.com",
    "turn.com",
    "undertone.com",
    "unityads.unity3d.com",
    "vungle.com",
    "yieldmo.com",
    "zedo.com",
    /* === Tracking/Analytics === */
    "2o7.net",
    "omtrdc.net",
    "omniture.com",
    "webtrends.com",
    "webtrendslive.com",
    "coremetrics.com",
    "atdmt.com",
    "atwola.com",
    "adbrite.com",
    "adclick.com",
    "adengage.com",
    "adflight.com",
    "adflow.com",
    "adfuse.com",
    "adjug.com",
    "adjuggler.com",
    "adlegend.com",
    "adler.com",
    "adlogix.com",
    "admanmedia.com",
    "admaster.com.cn",
    "admax.com.tw",
    "admedia.com",
    "admonitor.net",
    "adnetik.com",
    "adnology.com",
    "adomatic.com",
    "adpepper.com",
    "adperium.com",
    "adphenetics.com",
    "adplan-ds.com",
    "adplus.com.cn",
    "adpop.com",
    "adpremier.com",
    "adprofit.com",
    "adpv.com",
    "adready.com",
    "adrevolver.com",
    "adroll.com",
    "adrow.com",
    "adsage.com",
    "adscale.de",
    "adscale.nl",
    "adserving.com",
    "adshost.net",
    "adskeeper.co.uk",
    "adslime.com",
    "adsmart.com",
    "adsonar.com",
    "adspirit.de",
    "adstaq.com",
    "adsupply.com",
    "adsystem.com",
    "adtargeting.com",
    "adtech.de",
    "adtech.fr",
    "adtech.us",
    "adtracker.cz",
    "adtraffic.de",
    "adtraffic.com",
    "adtrader.com",
    "adtrader.pl",
    "adular.com",
    "adup-tech.com",
    "advangelists.com",
    "adviceads.com",
    "adview.asia",
    "adwheel.com",
    "adxcore.com",
    "adxperience.com",
    "adxpansion.com",
    "adyoulike.com",
    /* === Additional tracking domains === */
    "clicktale.net",
    "fullstory.com",
    "heapanalytics.com",
    "hotjar.com",
    "luckyorange.com",
    "mouseflow.com",
    "inspectlet.com",
    "crazyegg.com",
    "smartlook.com",
    "logrocket.com",
    "sentry.io",
    "rollbar.com",
    "bugsnag.com",
    "airbrake.io",
    "trackjs.com",
];

/// Path/query fragments used by ad delivery that may appear on mixed hosts.
const BLOCKED_PATTERNS: &[&str] = &[
    /* Ad paths */
    "/ads/",
    "/adserver/",
    "/advert/",
    "/advertisement/",
    "/banner/",
    "/bannerad/",
    "/click/",
    "/delivery/",
    "/doubleclick/",
    "/googleads/",
    "/googlesyndication/",
    "/pagead/",
    "/prebid/",
    "/pubads/",
    "/securepubads/",
    /* Tracking params */
    "adsbygoogle",
    "googleads",
    "doubleclick",
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_content",
    "utm_term",
    "fbclid",
    "gclid",
    "msclkid",
    "ttclid",
    "li_fat_id",
    "_hsenc",
    "_hsmi",
    "mc_cid",
    "mc_eid",
    /* Ad tech */
    "prebid",
    "headerbidding",
    "rtb",
    "programmatic",
    "ssp",
    "dsp",
    "adexchange",
    "adnxs",
    "adform",
    "criteo",
    "taboola",
    "outbrain",
    "revcontent",
    "mgid",
    "content.ad",
    "adblade",
    "earnify",
    "adnow",
    "adsterra",
    "propellerads",
    "popads",
    "popcash",
    "hilltopads",
    "admaven",
    "zeropark",
    "trafficjunky",
    "exoclick",
    "juicyads",
    "trafficfactory",
    "plugrush",
    "ero-advertising",
];

/// True when a URL should be dropped before it is fetched.
pub fn is_blocked(url: &str) -> bool {
    is_blocked_request(url, false)
}

/// Host-level check for top-level navigation. Tracking parameters and
/// ad-looking paths never block a page the user explicitly opened.
pub fn is_blocked_document(url: &str) -> bool {
    is_blocked_request(url, true)
}

/// Host blocks apply to every request. Path/query patterns are only used for
/// sub-resources: a normal page must not disappear because its own URL happens
/// to contain a tracking parameter such as `utm_source`.
fn is_blocked_request(url: &str, document: bool) -> bool {
    let Ok(parsed) = tauri::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }

    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }

    if BLOCKED_HOSTS
        .iter()
        .any(|blocked| host_matches(&host, blocked))
    {
        return true;
    }

    if document {
        return false;
    }

    let path = parsed.path().to_ascii_lowercase();
    let query = parsed.query().unwrap_or("").to_ascii_lowercase();
    BLOCKED_PATTERNS
        .iter()
        .any(|pattern| path.contains(pattern) || query.contains(pattern))
}

fn host_matches(host: &str, blocked: &str) -> bool {
    host == blocked
        || (host.len() > blocked.len()
            && host.ends_with(blocked)
            && host.as_bytes()[host.len() - blocked.len() - 1] == b'.')
}

/// Install the ad-blocker on the webview.
/// On Windows, uses WebView2 network interception for request-level blocking.
/// On other platforms, uses Tauri's navigation interception + cosmetic filters.
pub fn install(webview: &tauri::Webview) {
    install_cosmetic(webview);

    #[cfg(windows)]
    {
        install_windows_network_filter(webview, None);
    }

    #[cfg(not(windows))]
    {
        // Cosmetic filtering only: this webview engine does not expose a
        // request-level filter through Tauri. Host-level blocking still runs
        // in the browser's navigation handler.
        let _ = webview;
    }
}

/// Install the ad-blocker and let user-initiated popups open as tabs.
/// Unsolicited popups are discarded by the WebView2 engine callback.
pub fn install_with_popup<F>(webview: &tauri::Webview, open: F)
where
    F: Fn(String) + Send + 'static,
{
    install_cosmetic(webview);

    #[cfg(windows)]
    {
        install_windows_network_filter(webview, Some(Box::new(open)));
    }

    #[cfg(not(windows))]
    {
        let _ = (webview, open);
    }
}

/// Install cosmetic filter (CSS-based ad hiding) - works on all platforms
fn install_cosmetic(webview: &tauri::Webview) {
    let script = COSMETIC_SCRIPT;
    let _ = webview.eval(script);
}

fn is_web_url(url: &str) -> bool {
    tauri::Url::parse(url)
        .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
        .unwrap_or(false)
}

/// Windows: WebView2 network request interception and popup handling.
#[cfg(windows)]
fn install_windows_network_filter(
    webview: &tauri::Webview,
    popup: Option<Box<dyn Fn(String) + Send>>,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2WebResourceResponse, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
    };
    use webview2_com::{
        take_pwstr, NewWindowRequestedEventHandler, WebResourceRequestedEventHandler,
    };
    use windows::core::{w, BOOL, HSTRING, PWSTR};

    let result = webview.with_webview(move |platform| {
        let controller = platform.controller();
        let core = match unsafe { controller.CoreWebView2() } {
            Ok(core) => core,
            Err(err) => {
                eprintln!("adblock: cannot get WebView2 instance: {err}");
                return;
            }
        };
        let env = platform.environment();

        let mut request_token = 0i64;
        let mut popup_token = 0i64;
        unsafe {
            let _ =
                core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);

            let handler =
                WebResourceRequestedEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let request = args.Request()?;
                    let mut uri = PWSTR::null();
                    request.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);

                    // Do not let a tracking parameter or an ad-looking path
                    // take down the main document; host blocks still apply.
                    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    let document = args
                        .ResourceContext(&mut context)
                        .map(|_| context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)
                        .unwrap_or(false);
                    if !is_blocked_request(&uri, document) {
                        return Ok(());
                    }

                    let reasons = HSTRING::from("Blocked by Download Manager");
                    let headers = HSTRING::from("Content-Length: 0");
                    let response: ICoreWebView2WebResourceResponse =
                        env.CreateWebResourceResponse(None, 204, &reasons, &headers)?;
                    args.SetResponse(&response)?;
                    Ok(())
                }));

            if let Err(err) = core.add_WebResourceRequested(&handler, &mut request_token) {
                eprintln!("adblock: cannot register request filter: {err}");
            }

            if let Some(open) = popup {
                let handler =
                    NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        let uri = take_pwstr(uri);

                        let mut initiated = BOOL::from(false);
                        let _ = args.IsUserInitiated(&mut initiated);
                        if initiated.as_bool() && is_web_url(&uri) && !is_blocked(&uri) {
                            open(uri);
                        }
                        // In every case the original popup window is suppressed;
                        // allowed links are opened as a normal app tab instead.
                        args.SetHandled(true)?;
                        Ok(())
                    }));
                if let Err(err) = core.add_NewWindowRequested(&handler, &mut popup_token) {
                    eprintln!("adblock: cannot register popup filter: {err}");
                }
            }
        }
    });

    if let Err(err) = result {
        eprintln!("adblock: cannot install request filter: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_known_ad_hosts() {
        assert!(is_blocked(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js"
        ));
        assert!(is_blocked(
            "https://securepubads.g.doubleclick.net/tag/js/gpt.js"
        ));
        assert!(is_blocked("https://www.google-analytics.com/analytics.js"));
    }

    #[test]
    fn allows_normal_content() {
        assert!(!is_blocked("https://example.com/app.js"));
        assert!(!is_blocked("https://www.google.com/search?q=rust"));
        assert!(!is_blocked("https://cdn.jsdelivr.net/npm/vue.js"));
        assert!(!is_blocked("https://i.ytimg.com/vi/abc/hqdefault.jpg"));
        assert!(!is_blocked("about:blank"));
    }
}
