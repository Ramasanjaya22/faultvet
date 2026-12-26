//! Keys whose issuer gives them a fixed prefix. The prefix is the evidence, so
//! nothing here depends on how random the rest looks.
//!
//! One Aho-Corasick pass finds the prefixes; a regex per provider would dominate
//! the start-up time of a one-shot run.

use std::sync::LazyLock;

use aho_corasick::{AhoCorasick, MatchKind};

use super::SECRET;

/// What a key goes on with after its prefix.
#[derive(Clone, Copy)]
enum Body {
    /// Letters, digits, `_` and `-`.
    Word,
    /// The same and `.`, for keys in several parts.
    Dotted,
    /// Base64, with `/`, `+` and `=`.
    Base64,
    /// Two words joined by a colon.
    Colon,
}

impl Body {
    fn has(self, b: u8) -> bool {
        b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'-')
            || match self {
                Self::Word => false,
                Self::Dotted => b == b'.',
                Self::Colon => b == b':',
                Self::Base64 => matches!(b, b'/' | b'+' | b'=' | b'.'),
            }
    }
}

/// Prefix, body, and the shortest body that is a key. Short prefixes that could
/// start a word ask for more.
#[rustfmt::skip]
const PREFIXES: &[(&str, Body, usize)] = &[
    // Models and tools for them.
    ("sk-ant-", Body::Word, 16), ("sk-proj-", Body::Word, 6), ("sk-svcacct-", Body::Word, 16),
    ("sk-admin-", Body::Word, 16), ("sk-or-v1-", Body::Word, 16), ("sk-lf-", Body::Word, 20),
    ("sk-bf-", Body::Word, 20), ("sk-api-", Body::Word, 32), ("sk-kimi-", Body::Word, 20),
    ("gsk_", Body::Word, 20), ("xai-", Body::Word, 20), ("pplx-", Body::Word, 20),
    ("r8_", Body::Word, 30), ("nvapi-", Body::Word, 30), ("tgp_v1_", Body::Word, 20),
    ("pcsk_", Body::Word, 20), ("pckey_", Body::Word, 20), ("api_org_", Body::Word, 30),
    ("jina_", Body::Word, 40), ("tvly-", Body::Word, 20), ("lsv2_pt_", Body::Word, 20),
    ("lsv2_sk_", Body::Word, 20), ("llx-", Body::Word, 30), ("csk-", Body::Word, 30),
    ("fc-", Body::Word, 32), ("fw_", Body::Word, 24), ("co_", Body::Word, 40),
    ("e2b_", Body::Word, 40), ("dtn_", Body::Word, 40), ("wandb_v1_", Body::Word, 40),
    ("crsr_", Body::Word, 20), ("cog_", Body::Word, 40), ("bedrock-api-key-", Body::Base64, 40),
    ("ABSK", Body::Base64, 60), ("vck_", Body::Word, 24), ("elyxir_", Body::Word, 40),
    ("thog-secret-", Body::Word, 16), ("thog-key-", Body::Word, 16), ("slk_", Body::Word, 60),
    ("VF.DM.", Body::Dotted, 40), ("VF.", Body::Dotted, 40),
    // Source hosting, packages and CI.
    ("glpat-", Body::Dotted, 10), ("glptt-", Body::Word, 20), ("gldt-", Body::Word, 16),
    ("glrt-", Body::Dotted, 16), ("glrtr-", Body::Dotted, 16), ("glcbt-", Body::Word, 16),
    ("glsoat-", Body::Word, 16), ("glft-", Body::Word, 16), ("glimt-", Body::Word, 16),
    ("glffct-", Body::Word, 16), ("glagent-", Body::Word, 20), ("gloas-", Body::Word, 20),
    ("GR1348941", Body::Word, 16), ("npm_", Body::Word, 30), ("pypi-", Body::Word, 20),
    ("rubygems_", Body::Word, 40), ("CLOJARS_", Body::Word, 40), ("dckr_pat_", Body::Word, 10),
    ("dckr_oat_", Body::Word, 20), ("CCIPAT_", Body::Word, 30), ("CCIPRJ_", Body::Word, 30),
    ("bkua_", Body::Word, 30), ("ATATT3", Body::Base64, 30), ("ATBB", Body::Word, 28),
    ("ATCTT3", Body::Base64, 30), ("sgp_", Body::Word, 40), ("squ_", Body::Word, 30),
    ("sqp_", Body::Word, 30), ("sqa_", Body::Word, 30), ("AKCp", Body::Word, 60),
    ("cmVmdGtu", Body::Word, 40), ("snyk_", Body::Dotted, 40), ("lin_api_", Body::Word, 30),
    ("lin_oauth_", Body::Word, 40), ("figd_", Body::Word, 30), ("figo_", Body::Word, 30),
    ("PMAK-", Body::Word, 40), ("ntn_", Body::Word, 40), ("rdme_", Body::Word, 40),
    ("bkaa_", Body::Word, 30), ("bkaj_", Body::Word, 30), ("bkat_", Body::Word, 30),
    ("bkpt_", Body::Word, 30), ("cio", Body::Word, 32), ("pnu_", Body::Word, 30),
    ("pnb_", Body::Word, 30), ("API-", Body::Word, 25), ("sntrya_", Body::Word, 40),
    // Clouds, hosting and databases.
    ("GOCSPX-", Body::Word, 20), ("AIza", Body::Word, 20), ("ya29.", Body::Dotted, 20),
    ("1//0", Body::Word, 30), ("LTAI", Body::Word, 16), ("AVNS_", Body::Word, 15),
    ("cfut_", Body::Word, 40), ("cfat_", Body::Word, 40), ("cfk_", Body::Word, 40),
    ("v1.0-", Body::Word, 100), ("dop_v1_", Body::Word, 40), ("doo_v1_", Body::Word, 40),
    ("dor_v1_", Body::Word, 40), ("dapi", Body::Word, 32), ("dose", Body::Word, 32),
    ("dp.pt.", Body::Word, 30), ("dp.st.", Body::Dotted, 30), ("dp.ct.", Body::Word, 30),
    ("dp.sa.", Body::Word, 30), ("dp.scim.", Body::Word, 30), ("dp.audit.", Body::Word, 30),
    ("HRKU-", Body::Word, 30), ("fm2_", Body::Base64, 60), ("fm1a_", Body::Base64, 60),
    ("fm1r_", Body::Base64, 60), ("fo1_", Body::Word, 40), ("nfp_", Body::Word, 36),
    ("nfc_", Body::Word, 36), ("nfo_", Body::Word, 36), ("nfu_", Body::Word, 36),
    ("pul-", Body::Word, 40), ("rnd_", Body::Word, 28), ("napi_", Body::Word, 40),
    ("hvs.", Body::Word, 20), ("hvb.", Body::Word, 20), ("hvr.", Body::Word, 20),
    ("pscale_tkn_", Body::Dotted, 30), ("pscale_pw_", Body::Dotted, 30),
    ("pscale_oauth_", Body::Dotted, 30), ("mdb_sa_sk_", Body::Word, 30),
    ("AstraCS:", Body::Colon, 60), ("sb_secret_", Body::Word, 20), ("sbp_", Body::Word, 40),
    ("tskey-", Body::Word, 16), ("SWMKEY-1-", Body::Base64, 40), ("SWMTKN-1-", Body::Word, 60),
    ("ops_eyJ", Body::Base64, 60), ("AGE-SECRET-KEY-", Body::Word, 30), ("sha256~", Body::Word, 40),
    ("tk-us-", Body::Word, 40), ("ico-", Body::Word, 32), ("dnkey-", Body::Word, 60),
    ("vtwn_", Body::Word, 20), ("CCDB1_", Body::Word, 40), ("tsec_", Body::Word, 20),
    ("AKID", Body::Word, 32), ("AQVN", Body::Word, 35), ("vcp_", Body::Word, 24),
    ("vci_", Body::Word, 24), ("vca_", Body::Word, 24), ("vcr_", Body::Word, 24),
    ("dp.said.", Body::Word, 30), ("nfb_", Body::Word, 36), ("tk-eu-", Body::Word, 40),
    ("tk-osc-fr1-", Body::Word, 40), ("ory_pat_", Body::Word, 30), ("ory_at_", Body::Word, 30),
    ("sb_publishable_", Body::Word, 20),
    // Monitoring.
    ("glc_", Body::Base64, 30), ("glsa_", Body::Word, 30), ("sntrys_", Body::Base64, 30),
    ("sntryu_", Body::Word, 40), ("NRAK-", Body::Word, 20), ("NRJS-", Body::Word, 15),
    ("NRII-", Body::Word, 30), ("dt0c01.", Body::Dotted, 60), ("xaat-", Body::Word, 36),
    ("xapt-", Body::Word, 36), ("ddpat_", Body::Dotted, 30),
    ("NRAA-", Body::Word, 20), ("NRRA-", Body::Word, 30), ("dt0s01.", Body::Dotted, 60),
    ("dt0s02.", Body::Dotted, 60), ("hcxik_", Body::Word, 40), ("hcxlk_", Body::Word, 40),
    ("phx_", Body::Word, 30), ("phs_", Body::Word, 30), ("rootly_", Body::Word, 40),
    // Messages, payments and other services.
    ("xapp-", Body::Word, 20), ("xoxe.xox", Body::Dotted, 30), ("xoxe-", Body::Word, 30),
    ("whsec_", Body::Base64, 8), ("sk_live_", Body::Word, 8), ("sk_test_", Body::Word, 8),
    ("rk_live_", Body::Word, 8), ("rk_test_", Body::Word, 8), ("sk_prod_", Body::Word, 10),
    ("rk_prod_", Body::Word, 10), ("shpat_", Body::Word, 30), ("shpca_", Body::Word, 30),
    ("shppa_", Body::Word, 30), ("shpss_", Body::Word, 30), ("sq0atp-", Body::Word, 20),
    ("sq0csp-", Body::Word, 40), ("EAAA", Body::Word, 40), ("EAACEdEose0cBA", Body::Word, 20),
    ("EZAK", Body::Word, 50), ("EZTK", Body::Word, 50), ("duffel_live_", Body::Base64, 40),
    ("duffel_test_", Body::Base64, 40), ("shippo_live_", Body::Word, 30),
    ("shippo_test_", Body::Word, 30), ("FLWSECK_TEST-", Body::Word, 12), ("FLWSECK-", Body::Word, 30),
    ("FLWPUBK_TEST-", Body::Word, 30), ("xkeysib-", Body::Word, 60), ("xsmtpsib-", Body::Word, 60),
    ("mlsn.", Body::Word, 60), ("aio_", Body::Word, 28), ("p8e-", Body::Word, 32),
    ("s-s4t2ud-", Body::Word, 60), ("s-s4t2af-", Body::Word, 60), ("sm_aat_", Body::Word, 14),
    ("sm_pat_", Body::Word, 14), ("sm_sat_", Body::Word, 14), ("fio-u-", Body::Base64, 50),
    ("CFPAT-", Body::Word, 40), ("access-sandbox-", Body::Word, 36), ("pat-na1-", Body::Word, 36),
    ("pat-eu1-", Body::Word, 36), ("access-production-", Body::Word, 36),
    ("access-development-", Body::Word, 36), ("A3-", Body::Word, 30),
    ("tfp_", Body::Word, 40), ("os_v2_app_", Body::Word, 60), ("os_v2_org_", Body::Word, 60),
    ("dub_", Body::Word, 24), ("polar_oat_", Body::Word, 30), ("xwfp-", Body::Word, 30),
    ("re_", Body::Word, 32), ("pdl_live_", Body::Word, 50), ("pdl_sdbx_", Body::Word, 50),
    ("sk_org_", Body::Word, 20), ("pk_live_", Body::Word, 20), ("pk_test_", Body::Word, 20),
    ("rzp_live_", Body::Word, 14), ("rzp_test_", Body::Word, 14), ("ramp_sec_", Body::Word, 40),
    ("ramp_id_", Body::Word, 36), ("sub-c-", Body::Word, 36), ("pub-c-", Body::Word, 36),
    ("sec-c-", Body::Word, 36), ("secret-live-", Body::Base64, 30),
    ("secret-test-", Body::Base64, 30), ("secret_", Body::Word, 40), ("BBFF-", Body::Word, 28),
];

static PREFIX: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::builder()
        .match_kind(MatchKind::LeftmostLongest)
        .build(PREFIXES.iter().map(|(prefix, ..)| prefix))
        .expect("key prefixes")
});

/// Replaces every issued key in `text` whole, prefix included.
pub(super) fn keys(text: &str, count: &mut usize) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for found in PREFIX.find_iter(text) {
        let (_, body, shortest) = PREFIXES[found.pattern()];
        if found.start() < last || !starts_word(bytes, found.start()) {
            continue;
        }
        let end = found.end()
            + bytes[found.end()..]
                .iter()
                .take_while(|b| body.has(**b))
                .count();
        // A sentence may end right after the key.
        let end = found.start() + text[found.start()..end].trim_end_matches(['.', ':']).len();
        if end < found.end() + shortest || is_joined_words(&text[found.end()..end]) {
            continue;
        }
        out.push_str(&text[last..found.start()]);
        out.push_str(SECRET);
        last = end;
        *count += 1;
    }
    out.push_str(&text[last..]);
    out
}

/// Not in the middle of a word. The `n` of an escaped `\n` is not one.
fn starts_word(bytes: &[u8], at: usize) -> bool {
    match bytes[..at] {
        [.., b'\\', b'n' | b'r' | b't'] => true,
        [.., before] => !before.is_ascii_alphanumeric(),
        [] => true,
    }
}

/// `your-api-key-goes-here`: lower-case words, no digits.
fn is_joined_words(body: &str) -> bool {
    body.contains(['-', '_'])
        && body
            .split(['-', '_'])
            .all(|part| part.len() < 16 && part.bytes().all(|b| b.is_ascii_lowercase()))
}
