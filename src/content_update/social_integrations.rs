use anyhow::{Context, Result};

pub(super) const FEATURES: &str = "data/features.csv";
pub(super) const TRACKING: &str = "data/tracking_events.csv";
pub(super) const SETTINGS: &str = "data/advance_settings.csv";

// Use an explicit list so in-game social features and purchase validation
// keep their existing behavior. Some rows are legacy flags read by this table
// only, so changing them gives no assurance about the app's SDKs.
const DISABLED_FEATURES: &[&str] = &[
    "AdColonyVideoAds",
    "AdColonyVideoAdsForAndroid",
    "AndroidGoogleLoginPopup",
    "AppRater",
    "AutomaticGoogleLoginFirstTime",
    "CampaignTimeLimitedOffers",
    "DynamicPromo",
    "FacebookConnect",
    "FacebookLike",
    "FacebookLoginWarning",
    "FacebookOpenGraph",
    "FacebookRenewSystemCredentials",
    "ForumsButton",
    "GameCenter",
    "GameCenterChallenge",
    "GoogleServiceAchievements",
    "GoogleServiceReauthorize",
    "HelperVideoAds",
    "Helpshift",
    "HelpshiftChat",
    "ManualTimeLimitedOffers",
    "RequestFacebookBirthdayAndEmail",
    "SDKAdcolony",
    "SDKFacebookActivate",
    "SDKFiksu",
    "SDKInMobi",
    "SDKMobileAppTracker",
    "SDKTapjoy",
    "StarterPackOffers",
    "TimeLimitedOffers",
    "TutorialShowFBLoginUntilLvl",
    "UnityVideoAds",
    "UnityVideoAdsForAndroid",
    "VungleVideoAds",
    "VungleVideoAdsForAndroid",
    "WebViewFaq",
];

const INTEGRATION_HINTS: &[&str] = &[
    "TID_HINT_CONNECT_TO_SAVE",
    "TID_HINT_CONNECT_TO_SAVE_ANDROID",
    "TID_HINT_FACEBOOK_LIKE",
    "TID_HINT_FACEBOOK_LIKE_MOBILE",
    "TID_HINT_FAQ_MULTIPLE_DEVICES",
    "TID_HINT_SETTINGS_HELPSHIFT",
];

pub(super) fn disable_features(bytes: &[u8]) -> Result<Vec<u8>> {
    patch_csv(bytes, ["Name", "Enabled"], |row, [name, enabled]| {
        if DISABLED_FEATURES.contains(&row[name]) {
            row[enabled] = "false";
        }
    })
}

pub(super) fn disable_tracking(bytes: &[u8]) -> Result<Vec<u8>> {
    patch_csv(bytes, ["Enabled"], |row, [enabled]| row[enabled] = "false")
}

pub(super) fn disable_personalised_offers(bytes: &[u8]) -> Result<Vec<u8>> {
    patch_csv(
        bytes,
        ["Name", "DefaultValue", "UserConfigDisabled"],
        |row, [name, default, disabled]| {
            if row[name] == "PersonalisedOffers" {
                row[default] = "false";
                row[disabled] = "true";
            }
        },
    )
}

pub(super) fn remove_hints(bytes: &[u8]) -> Result<Vec<u8>> {
    patch_csv(bytes, ["LoadingHintTIDs"], |row, [hint]| {
        if INTEGRATION_HINTS.contains(&row[hint]) {
            row[hint] = "";
        }
    })
}

fn patch_csv<const N: usize>(
    bytes: &[u8],
    names: [&str; N],
    patch: impl Fn(&mut [&str], [usize; N]),
) -> Result<Vec<u8>> {
    let mut input = csv::Reader::from_reader(bytes);
    let headers = input.headers()?.clone();
    let mut columns = [0; N];
    for (column, name) in columns.iter_mut().zip(names) {
        *column = headers.iter().position(|field| field == name)
            .with_context(|| format!("missing {name} column"))?;
    }

    let terminator = if bytes.split_inclusive(|&byte| byte == b'\n')
        .next().is_some_and(|line| line.ends_with(b"\r\n"))
    {
        csv::Terminator::CRLF
    } else {
        csv::Terminator::Any(b'\n')
    };
    let mut output = csv::WriterBuilder::new().terminator(terminator).from_writer(Vec::new());
    output.write_record(&headers)?;
    let mut rows = input.records();
    output.write_record(&rows.next().context("missing CSV column types")??)?;
    for row in rows {
        let row = row?;
        let mut fields: Vec<_> = row.iter().collect();
        patch(&mut fields, columns);
        output.write_record(fields)?;
    }
    Ok(output.into_inner()?)
}
