//! ClientHello and the encrypted login that establishes the session cipher.
use super::*;

pub(super) const BAD_CREDENTIALS_TEXT: &str = "Login failed! Your account could not be verified. Please contact the server operator. If this is unexpected, please open an issue on GitHub.";

/// Shown when extended client integration turns an untagged client away.
pub(super) const EXTENDED_REQUIRED_TEXT: &str = "This server requires a client patched with hd-patcher > 0.4.0. Please reinstall the build provided by the server operator. If this is unexpected, please open an issue on GitHub.";

/// [`EXTENDED_REQUIRED_TEXT`] in hd-mobile mode, where the app patches the client.
pub(super) const HD_MOBILE_REPATCH_TEXT: &str = "Your game needs to be patched again. Please open hd-mobile, patch the game again and reinstall it. If this happens repeatedly, please open an issue on GitHub.";

impl Session<'_> {
    pub(super) fn hello(&mut self, frame: &Frame, step: &mut Step) -> Result<()> {
        ensure!(
            frame.msg_type == ClientHello::TYPE,
            "expected ClientHello, got {}",
            catalogue::label(frame.msg_type)
        );
        step.records
            .push(record_in(frame, frame.payload.clone(), false));
        let hello = ClientHello::from_bytes(&frame.payload)?;
        ensure!(
            frame.version == 0,
            "ClientHello frame version {}",
            frame.version
        );
        hello.check_supported()?;
        tracing::info!(fingerprint = %hello.fingerprint, "ClientHello accepted");
        let challenge = crypto::random::<24>()?;
        push_clear(step, &ServerHello { challenge });
        self.state = State::AwaitLogin { challenge, fingerprint: hello.fingerprint };
        Ok(())
    }

    pub(super) fn login(&mut self, frame: &Frame, challenge: [u8; 24], needs_update: bool, step: &mut Step) -> Result<()> {
        if frame.payload.len() < 32 {
            bail!("Login missing public key");
        }
        let client_public: [u8; 32] = frame.payload[..32].try_into()?;
        let key = crypto::shared(&self.config.secret, &client_public)?;
        let server_public =
            x25519_dalek::x25519(self.config.secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        // The client derives the login nonce from whichever server-key copy it
        // embedded. An untagged client uses the real key (tag 0); a patched
        // client uses a value identifying its patch. Try each candidate nonce
        // key until the Login authenticates and echoes the challenge.
        let (tag, nonce_key, plain) = crate::protocol::client_tag::candidates(
            &server_public,
            self.config
                .hd_mobile
                .then_some(self.config.pinned_patcher_version)
                .flatten(),
            self.config.patcher_version_bounds.get(),
        )
        .into_iter()
        .find_map(|(tag, nonce_key)| {
                let plain = crypto::open(
                    &key,
                    &crypto::nonce(&[&client_public, &nonce_key]),
                    &frame.payload[32..],
                )
                .ok()?;
                (plain.len() >= 48 && plain[..24] == challenge).then_some((tag, nonce_key, plain))
            })
            .ok_or_else(|| {
                anyhow::anyhow!("Login authentication failed (no client tag matched)")
            })?;
        let client_tag = crate::protocol::client_tag::decode(tag);
        self.patcher_version = client_tag.map(|tag| tag.version);
        match client_tag {
            Some(d) => tracing::info!(
                tag = format_args!("{tag:#010x}"),
                revision = d.revision,
                version = format_args!("{}.{}.{}", d.version.0, d.version.1, d.version.2),
                abi = d.abi,
                allow_local_ranges = d.allow_local_ranges,
                bootstrap_url = d.bootstrap_url,
                side_by_side = d.side_by_side,
                keep_login_on_kick = d.keep_login_on_kick,
                "client patch tag detected"
            ),
            None => tracing::debug!("untagged client"),
        }
        step.records.push(record_in(frame, plain.clone(), true));
        let client_nonce: [u8; 24] = plain[24..48].try_into()?;
        tracing::info!(body_len = plain.len() - 48, "authenticated Login decrypted");

        if self.config.after_login.as_ref().is_some_and(Vec::is_empty) {
            tracing::info!("Login response suppressed by --after-login none");
            return Ok(());
        }

        // Decode the ID high/low + token prefix and check it against the store.
        // Extended client integration (default) turns untagged clients away; a
        // future hd-patcher (> 0.4.0) supplies the kind-9 logout fix, so for now
        // any tagged client is accepted and only tag 0 is refused.
        let default_kind = login_notice_kind(self.config.extended_client_integration, tag);
        self.in_game_notices = default_kind == EXTENDED_TEXT_NOTICE;
        let mut refusal = if self.config.extended_client_integration && tag == 0 {
            tracing::warn!("untagged client turned away (extended client integration)");
            telemetry::message_failed("rejected", "untagged client");
            let text = if self.config.hd_mobile { HD_MOBILE_REPATCH_TEXT } else { EXTENDED_REQUIRED_TEXT };
            Some((text, default_kind))
        } else {
            None
        };
        if refusal.is_none() && !needs_update && let Some(store) = &self.config.accounts {
            match store.login(&plain[48..]) {
                Ok(account) if let Some((text, kind)) = store.take_kick_notice(account.id) => {
                    tracing::info!(account_id = account.id, "login refused once to explain the last kick");
                    refusal = Some((text, kind.unwrap_or(default_kind)));
                }
                Ok(account) => {
                    telemetry::signed_in(account.id, self.patcher_version);
                    self.account = Some(account);
                    self.displaced = store.claim_hd_mobile_session();
                    self.client_identity = store.hd_mobile_identity(&plain[48..]);
                }
                Err(error) if error.is::<BadCredentials>() => {
                    tracing::warn!(%error, "login rejected");
                    telemetry::message_failed("rejected", &error);
                    refusal = Some((BAD_CREDENTIALS_TEXT, default_kind));
                }
                Err(error) => return Err(error),
            }
        }
        let (account_id, pass_token) = self
            .client_identity
            .as_ref()
            .map(|(id, token)| (*id, token.as_str()))
            .or_else(|| {
                self.account
                    .as_ref()
                    .map(|account| (account.id, account.pass_token.as_str()))
            })
            .unwrap_or((self.config.account_id, self.config.pass_token.as_str()));

        tracing::debug!(
            account_id,
            uses_account_store = self.account.is_some(),
            "login identity selected"
        );
        let server_nonce = crypto::random::<24>()?;
        let session_key = crypto::random::<32>()?;
        let default_response;
        let (first, remaining) = if let Some((text, kind)) = refusal {
            default_response = Outgoing::new(&StatusNotice::new(kind, text));
            (&default_response, &[][..])
        } else if needs_update {
            let update = self.config.updates.as_ref().expect("update requested");
            tracing::info!(master = %update.master, "client content update required");
            let mut notice = StatusNotice::new(7, "");
            notice.text = Some(update.manifest.clone());
            notice.message = None;
            default_response = Outgoing::new(&notice);
            (&default_response, &[][..])
        } else if let Some(messages) = &self.config.after_login {
            messages.split_first().expect("empty list handled above")
        } else {
            default_response = Outgoing::new(&LoginOk {
                tail: self.config.login_ok_tail,
                ..LoginOk::development(account_id, pass_token)
            });
            (&default_response, &[][..])
        };
        let first = self.versioned_notice(first);
        let mut response = server_nonce.to_vec();
        response.extend_from_slice(&session_key);
        response.extend_from_slice(&first.body);
        let mut sealed = crypto::seal(
            &key,
            &crypto::nonce(&[&client_nonce, &client_public, &nonce_key]),
            &response,
        );
        if first.corrupt {
            sealed[0] ^= 1;
        }
        step.records.push(Record {
            direction: Direction::ServerToClient,
            msg_type: first.msg_type,
            version: 0,
            body: first.body.clone(),
            encrypted: true,
        });
        step.replies.push(Frame {
            msg_type: first.msg_type,
            version: 0,
            payload: sealed,
        });
        tracing::info!(label = %catalogue::label(first.msg_type), corrupt = first.corrupt, "sent encrypted Login response");
        if refusal.is_some() {
            self.state = State::LoginRejected;
            return Ok(());
        }
        if needs_update {
            self.state = State::UpdateSent;
            return Ok(());
        }
        let mut tx = Cipher::new(
            session_key,
            server_nonce,
            self.config.s2c_nonce_steps.clone(),
        );
        for out in remaining {
            let (record, reply) = seal(&mut tx, &self.versioned_notice(out));
            step.records.push(record);
            step.replies.push(reply);
        }
        self.state = State::Established {
            rx: Cipher::new(session_key, client_nonce, vec![2]),
            tx,
            ready_handled: false,
            sent: remaining.len() as u32,
            acked: 0,
            replied_types: Default::default(),
            seen: Default::default(),
        };
        Ok(())
    }
}
