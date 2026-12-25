use super::{options::parse_stat, replies::*, *};
use crate::{config, game, protocol, storage};
use std::path::{Path, PathBuf};
use clap::{CommandFactory, FromArgMatches, Parser};
use crate::protocol::{messages::{AiHomeData, OwnHomeData}, Message};

mod options;
mod replies;
