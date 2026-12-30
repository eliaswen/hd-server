//! Messages and reply rules built from the options.
use std::path::Path;

use anyhow::{Context, Result, ensure};

use super::Options;
use crate::{
    game,
    net::session::{Config, Outgoing},
    protocol::{
        self, catalogue,
        messages::{AiHomeData, AiTownData, OwnHomeData},
    },
};

pub(super) fn after_ready(specs: &[String]) -> Result<Vec<Outgoing>> {
    if specs.is_empty() {
        return Ok(Config::default_after_ready());
    }
    parse_outgoing_specs("--after-ready", specs)
}

pub(super) fn parse_outgoing_specs(flag: &str, specs: &[String]) -> Result<Vec<Outgoing>> {
    if specs.len() == 1 && specs[0] == "none" {
        return Ok(Vec::new());
    }
    specs
        .iter()
        .map(|spec| {
            let out = Outgoing::parse(spec).with_context(|| format!("{flag} {spec:?}"))?;
            // This is pretty useless, ngl
            //anyhow::ensure!(!matches!(out.msg_type,29997|20103), "refusing unsafe post-login type {} (29997 desynchronises the client; 20103 forces an error state)",out.msg_type);
            if catalogue::origin(out.msg_type) != Some(catalogue::Origin::Server)
                || !catalogue::is_known(out.msg_type)
            {
                tracing::warn!(
                    msg_type = out.msg_type,
                    "not a server message in the client's factory; the client cannot decode it"
                );
            }
            if out.body.is_empty() && catalogue::classes(out.msg_type).any(|c| c.has_body_decoder())
            {
                tracing::warn!(
                    msg_type = out.msg_type,
                    "empty body for a class with a body decoder; it may fail to decode"
                );
            }
            Ok(out)
        })
        .collect()
}

pub(super) fn configured_after_ready(
    specs: &[String],
    home_json: Option<&Path>,
    progress: game::progression::Overrides,
) -> Result<Vec<Outgoing>> {
    progress.check_after_ready(specs)?;
    if !specs.is_empty() {
        return after_ready(specs);
    }
    let home = home_json
        .map(|path| game::home::HomeData::load(path).context("--home-json"))
        .transpose()?
        .unwrap_or_default();
    Ok(vec![Outgoing::new(&progress.apply(home.message())?)])
}

/// Greg's AI farm (28383 payload), read from the resources directory when visiting.
pub(super) const GREG_HOME_FILE: &str = "home-greg.json";
/// Greg's town (28557 payload): the client's own `ai_town.json`, unchanged.
pub(super) const GREG_TOWN_FILE: &str = "ai_town.json";

pub(super) fn load_home_json(path: &Path, flag: &str) -> Result<[serde_json::Value; 3]> {
    let bytes =
        std::fs::read(path).with_context(|| format!("reading {flag} {}", path.display()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid {flag} JSON in {}", path.display()))?;
    let blob = |key: &str| -> Result<serde_json::Value> {
        let v = value
            .get(key)
            .with_context(|| format!("{flag} {}: missing key {key:?}", path.display()))?;
        anyhow::ensure!(
            v.is_object(),
            "{flag} {}: key {key:?} must be a JSON object",
            path.display()
        );
        Ok(v.clone())
    };
    Ok([blob("a")?, blob("b")?, blob("c")?])
}

type ReplyRules = Vec<(u16, Vec<Outgoing>)>;

pub(super) fn configured_replies(args: &Options) -> Result<(ReplyRules, Vec<u16>)> {
    let mut rules = if args.no_default_replies {
        Vec::new()
    } else {
        Config::default_replies()
    };
    let mut repeat = if args.no_default_replies {
        Vec::new()
    } else {
        vec![19838]
    };
    ensure!(
        !args.dev_friends || args.friends_file.is_none(),
        "dev_friends requires disabling friends_file (custom friend list)"
    );
    if args.dev_friends {
        rules.retain(|(kind, _)| *kind != 19838);
        rules.push((
            19838,
            vec![Outgoing::new(&protocol::messages::FriendList(
                game::dev_friends::entries(),
            ))],
        ));
        if !repeat.contains(&19838) {
            repeat.push(19838);
        }
    }
    if let Some(path) = &args.friends_file {
        let entries: Vec<protocol::messages::FriendEntry> = serde_json::from_slice(
            &std::fs::read(path)
                .with_context(|| format!("reading friends file {}", path.display()))?,
        )
        .context("invalid friends JSON")?;
        ensure!(entries.len() <= 10000, "friend list too large");
        ensure!(
            entries
                .iter()
                .all(|e| e.values.iter().all(|&v| v <= i32::MAX as u32)),
            "friend values must be non-negative signed VInts"
        );
        tracing::info!(count=entries.len(),path=%path.display(),"configured experimental friend list; numeric field meanings and friend visits remain unverified");
        rules.retain(|(kind, _)| *kind != 19838);
        rules.push((
            19838,
            vec![Outgoing::new(&protocol::messages::FriendList(entries))],
        ));
        if !repeat.contains(&19838) {
            repeat.push(19838);
        }
    }
    // Greg's AI farm lives beside the other runtime tables, so visits follow --resources-dir.
    let greg_home = args.resources_dir.join(GREG_HOME_FILE);
    if !greg_home
        .try_exists()
        .with_context(|| format!("checking Greg home {}", greg_home.display()))?
    {
        tracing::warn!(path=%greg_home.display(),"Greg home missing; Greg rule disabled");
    } else {
        rules.push((
            13198,
            vec![Outgoing::new(&AiHomeData {
                home: OwnHomeData {
                    blobs: load_home_json(&greg_home, "Greg home")?,
                    ..OwnHomeData::default()
                },
            })],
        ));
        repeat.push(13198);
    }
    let greg_town = args.resources_dir.join(GREG_TOWN_FILE);
    if !greg_town
        .try_exists()
        .with_context(|| format!("checking Greg town {}", greg_town.display()))?
    {
        tracing::warn!(path=%greg_town.display(),"Greg town missing; visits to it are refused");
    } else {
        let town: serde_json::Value = std::fs::read(&greg_town)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(serde_json::from_slice(&bytes)?))
            .with_context(|| format!("reading Greg town {}", greg_town.display()))?;
        ensure!(town.is_object(), "Greg town {} must be a JSON object", greg_town.display());
        let mut home = OwnHomeData::default();
        home.blobs[2] = town;
        rules.push((11833, vec![Outgoing::new(&AiTownData { home })]));
        repeat.push(11833);
    }
    for (flag, entries, every) in [
        ("--reply", &args.replies, false),
        ("--reply-every", &args.replies_every, true),
    ] {
        for rule in entries {
            let (trigger, specs) = rule
                .split_once('=')
                .with_context(|| format!("{flag} {rule:?}: expected TRIGGER=SPEC"))?;
            let trigger = trigger.parse().with_context(|| format!("{flag} trigger"))?;
            let specs = specs.split('+').map(String::from).collect::<Vec<_>>();
            rules.push((trigger, after_ready(&specs)?));
            if every && !repeat.contains(&trigger) {
                repeat.push(trigger);
            }
        }
    }
    Ok((rules, repeat))
}
