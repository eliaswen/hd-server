//! Message table from a static byte-sweep of libg.so 1.43.150 (x86).
//! Columns: type, vtable (ELF VA), body decoder (ELF VA).
//!
//! Each message with a known role is preceded by a comment describing what
//! static analysis of libg.so established about it. Messages without a
//! comment are not yet documented.

pub(super) const RAW: &[(u16, u32, u32)] = &[
    (10066, 0xb34fa4, 0x4a158e),
    (10067, 0xb39f3c, 0x34fc12),
    // 10099: Client->server DecryptFailure: BE32 type of a server frame that failed decryption;
    // the client then resets the connection. Also queued at login state 5 (catalogue.rs).
    (10099, 0xb24e18, 0x146940),
    // 10101: Login: client->server encrypted login envelope (public key plus sealed
    // challenge/nonce/body). Empty decoder, send-only (messages.rs ids::LOGIN).
    (10101, 0xb27d04, 0x615010),
    (10102, 0xb258cc, 0x53ab0a),
    // 10108: PurchaseTransactionStarted: An empty notification emitted when purchase or
    // transaction processing is initiated; its server-side effect is unknown.
    (10108, 0xb34908, 0x50ae4c),
    (10141, 0xb15bc0, 0x1812c6),
    // 10166: Leader opts a neighbourhood member out of the next Derby (bool false + member id).
    (10166, 0xb1fcac, 0x5cd6be),
    // 10213: RequestHelpers: Requests helper-bar data when the relevant tab is selected, subject
    // to client state and manager gates.
    (10213, 0xb1baa8, 0x404a68),
    // 10219: ClientInfo: phase-4 request sent in screen state 0x5d. Fields: int +0x34 (default
    // -1), +0x38, +0x3c, +0x40. No reply observed.
    (10219, 0xb441c4, 0x448990),
    // 10256: never sent (constructed only by the message factory or not at all). Body: VInt
    // field_34; VInt field_38; VInt field_3c; VInt field_40; bit-packed bool field_44.
    (10256, 0xb49b68, 0x3f14c8),
    // 10268: never sent (constructed only by the message factory or not at all). Body: empty (0
    // bytes).
    (10268, 0xb3e99c, 0x6bec7a),
    // 10366: PostLoginReady: fieldless client->server message after LoginOk (ctor 0xdc646, empty
    // decoder). Also sent on return from a visit.
    (10366, 0xb34dbc, 0x615010),
    // 10520: Report a player (reason 1) or a neighbourhood public message (reason 2).
    (10520, 0xb314fc, 0x3bc4cc),
    // 10543: Empty. Never sent: the factory has no case for it and its ctors are uncalled.
    (10543, 0xb43bb8, 0x688084),
    // 10556: Accept a received neighbourhood invitation; LogicLong from the invitation entry.
    (10556, 0xb4934c, 0x251ae6),
    // 10705: Empty. Facebook logout notification from FacebookManager.
    (10705, 0xb4ab6c, 0x3459ce),
    // 10860: DeleteNeighborhoodPublicMessage: Confirms deletion of a neighbourhood public leader
    // message, using an identifier from the popup.
    (10860, 0xb465e4, 0x255bc4),
    // 10901: never sent (constructed only by the message factory or not at all). Body: empty (0
    // bytes).
    (10901, 0xb36b8c, 0x615010),
    (10987, 0xb27c3c, 0x36a98a),
    // 10993: GetFarmLikeStatus: Queries farm-like status for two IDs before enabling the farm-like
    // flow; exact ID roles remain unknown.
    (10993, 0xb24244, 0x673bc0),
    (11023, 0xb333e8, 0x1a30b2),
    // 11124: never sent (constructed only by the message factory or not at all). Body: empty (0
    // bytes).
    (11124, 0xb31e00, 0x615010),
    (11282, 0xb100c4, 0x469f00),
    // 11292: EndClientTurn: client->server turn batch. Header: VInt tick counter at 30 Hz and a
    // VInt state checksum, then commands. Observed roughly every 10 s.
    (11292, 0xb2c448, 0x1fd7b8),
    // 11316: DerbyBuyTask: Derby task-screen purchase action sends a payload-free request.
    (11316, 0xb10a4c, 0x52642e),
    (11362, 0xb19d88, 0x604078),
    // 11415: purpose not established. Body: LogicLong id (two BE32 words, 8 bytes); on the main
    // path = mgr+0x48c (current instance id).
    (11415, 0xb1e4e0, 0x541c2c),
    (11489, 0xb48fec, 0x20b5fc),
    // 11747: AcceptFriendRequest: Accepts a pending friend request associated with the selected
    // item ID.
    (11747, 0xb38d7c, 0x198272),
    // 11833: Mode-entry notification for mode 8 (ModeManager). Handler not yet added.
    (11833, 0xb31ddc, 0x45a204),
    // 11923: OpenLayoutSlots: The client sends its current context mode while constructing the
    // layout-slots interface.
    (11923, 0xb4a030, 0xd3e06),
    // 12041: never sent (constructed only by the message factory or not at all). Body: LogicLong
    // (two BE32 halves).
    (12041, 0xb485b8, 0x6a3a28),
    // 12215: Greg purchase request, four VInts identifying the listing.
    (12215, 0xb14994, 0x629520),
    // 12281: FillBoatCrate: Requests completion of a boat order row through the ship-orders UI.
    (12281, 0xb1a8d8, 0x2bdf5c),
    // 12328: SpeedUpDerbyTask: Requests a Derby task speed-up after pressing BtnSpeedUp.
    (12328, 0xb47480, 0x707bea),
    (12392, 0xb28af0, 0x6a561e),
    // 12453: HideFriend: Requests hiding the selected friend from the friend-book UI.
    (12453, 0xb1df18, 0x198272),
    // 12575: RequestLetters: Requests or refreshes data associated with the letters screen; flag
    // distinguishes an additional context whose meaning remains unknown.
    (12575, 0xb4a1c8, 0x414c98),
    // 12651: InvitePlayerToNeighborhood: Confirms an invitation of the selected player to the
    // neighborhood.
    (12651, 0xb35474, 0x96696),
    // 12688: RequestNeighborhoodTradingStats: Requests data in the neighborhood trading statistics
    // flow using two current-context identifiers.
    (12688, 0xb18494, 0x3d9664),
    // 12771: DiscardNeighborhoodTask: Confirming the discard of a neighbourhood task (discard
    // popup 0x65d44c, handler 0x625ea2) sends task fields, two context ids and a flag; type-1
    // tasks send 18167 instead.
    (12771, 0xb315b4, 0x5fc47c),
    (12793, 0xb30ce8, 0x43506e),
    (12857, 0xb174e4, 0x318cf2),
    // 12867: RequestFollowerBar: A one-shot empty request is sent in follower-bar initialization;
    // the exact requested dataset remains unknown.
    (12867, 0xb4a2f8, 0x46ff1e),
    // 12886: DonateNeighborhoodOrder: A neighbourhood trading donation request is sent from order
    // UI.
    (12886, 0xb11e60, 0xbd404),
    // 13038: purpose not established. Body: LogicLong own id (msg+0x38 = clone of mgr+0, written
    // first); LogicLong instance id (msg+0x34 = clone of mgr+0x48c).
    (13038, 0xb2edc4, 0x22782a),
    // 13198: Client->server 'Entered mode 3' (visit another farm). VInt selector, body 00 in every
    // capture; sent by ModeManager after the mode switch.
    (13198, 0xb3be88, 0x30ba20),
    (13280, 0xb42df4, 0x380c10),
    // 13388: never sent (constructed only by the message factory or not at all). Body: VInt
    // msg+0x34.
    (13388, 0xb19ee0, 0x2ba552),
    // 13447: HomeRequest: phase-4 home/entity sync request, sent while world+0x230 != 2. Answered
    // by 23549.
    (13447, 0xb229f0, 0x68255c),
    // 13568: NeighborhoodStreamEntriesSeen: Acknowledges neighbourhood stream entries
    // (chat/notification stream) that were unseen: IDs of entries whose unseen flag [entry+0x1e]
    // is set are sent and the flag is cleared locally, i.e. mark-as-seen. Unseen flag is set to 1
    // by the entry constructor (0x16fd2c) for newly created entries.
    (13568, 0xb3f1c8, 0x5e64d8),
    // 13765: ChangeNeighborhoodMemberRole: Requests a change to a neighborhood member's role,
    // including leader promotion after confirmation.
    (13765, 0xb222a0, 0x1c42ae),
    // 13864: LoadingStateReady: fieldless phase-4 message sent in screen state 0x5b; writes no
    // state.
    (13864, 0xb12858, 0x615010),
    (13902, 0xb19e2c, 0x3e8650),
    // 13974: ConfirmLostFarmRecovery: Sent on Confirm of popup mode 12 'Enter recovery code'
    // (Recover lost farm); the LogicLong is the popup target ID [popup+0x9c] or, if zero, the own-
    // player ID; the typed code is not read on this path.
    (13974, 0xb403c8, 0x403b84),
    (14004, 0xb3e540, 0x668efa),
    // 14102: Client->server message (ctor 0x128eae).
    (14102, 0xb47784, 0x1161f4),
    // 14144: purpose not established. Body: empty.
    (14144, 0xb28c58, 0x5edae2),
    // 14183: never sent (constructed only by the message factory or not at all). Body: VInt
    // (signed, variable width).
    (14183, 0xb3d960, 0x6bb0d0),
    // 14275: NeighborhoodRequestBoardRefresh: Sent when a row countdown on the neighbourhood
    // request board (TID_NEIGHBORHOOD_TRADING_REQUEST_AGAIN_TIMER) crosses zero; sets the
    // manager's pending flag [mgr+0x14]=1 and asks the server for a board refresh.
    (14275, 0xb408d4, 0x234b4a),
    // 14435: SendPersonalTrain: Send the personal train to pick up selected eligible neighbourhood
    // visitors.
    (14435, 0xb27240, 0x5013a4),
    // 14497: PlayerFollowerCountRequest: Asks the server for the follower count of the current
    // farm; sent when the follower count is unknown (manager value -1) and on game-state refresh.
    (14497, 0xb24268, 0x66b70a),
    // 14543: Decline a received neighbourhood invitation; LogicLong from the invitation entry.
    (14543, 0xb421cc, 0x32de46),
    // 14581: Mode-entry notification for mode 7 (ModeManager). Handler not yet added.
    (14581, 0xb3c3d8, 0x2dfc76),
    // 14690: NeighborhoodDefaultSearch: Requests default neighborhood discovery with filtered
    // friend IDs and the current language when default search filters and an empty query are
    // selected.
    (14690, 0xb2ecbc, 0x2df740),
    // 14796: never sent (constructed only by the message factory or not at all). Body: empty (0
    // bytes).
    (14796, 0xb239cc, 0x6bd08e),
    // 14821: purpose not established. Body: LogicLong own id (msg+0x38 = mgr+0, written first);
    // LogicLong instance id (msg+0x34 = mgr+0x48c).
    (14821, 0xb1fc88, 0x187424),
    // 15174: NeighborhoodRequestResponse: Accept or decline a pending neighbourhood request
    // notification (join request) shown in the neighbourhood stream: Accept/Decline buttons on the
    // entry, Visit button excluded.
    (15174, 0xb29830, 0x4a2eb6),
    // 15203: NewspaperDynamicAdAction: Sent when the player acts on a newspaper dynamic-ad story
    // (story types 0x14 'Pda' dynamic_ad and 0x16 'Pdaw' dynamic_ad_2col): the sender queues the
    // message, broadcasts it, and removes the local entry.
    (15203, 0xb2cdb4, 0x371378),
    // 15568: RemoveFriendOrRequest: The client sends a target player ID to decline an incoming
    // request, cancel an outgoing request, or remove a friend.
    (15568, 0xb46e74, 0x198272),
    // 15840: RequestDerbyLeagueLeaderboard: Opening the Derby league leaderboard sends a request
    // with an optional context identifier.
    (15840, 0xb3ae30, 0x3beb92),
    // 16026: UnblockFriend: The blocked-friends UI sends the selected player identifier when
    // Unblock is pressed.
    (16026, 0xb13b7c, 0x198272),
    // 16063: BoatLeaderboardGlobalTabRequest: Requests the non-friends boat leaderboard with an
    // optional player identifier.
    (16063, 0xb1daf0, 0x126cd4),
    // 16368: AvatarHomeIdentityReport: client->server, 8-byte body, a raw copy of avatar
    // +0x00/+0x04. Sent once; own-account vs loaded-home identity unresolved.
    (16368, 0xb2e718, 0x198272),
    (16389, 0xb2b42c, 0x231362),
    // 16449: GhostAccount: Requests an account ghosting operation from either automatic or user-
    // confirmed account-transition paths.
    (16449, 0xb1792c, 0x1a3252),
    (16487, 0xb28acc, 0x23056a),
    // 16560: purpose not established. Body: BE32 signed length + opaque bytes (-1 = null).
    (16560, 0xb39f84, 0x546482),
    // 16627: never sent (constructed only by the message factory or not at all). Body: empty.
    (16627, 0xb17908, 0xe5f70),
    // 16707: never sent (constructed only by the message factory or not at all). Body: VInt
    // unknown (variable width).
    (16707, 0xb485dc, 0x1170e6),
    (16843, 0xb1832c, 0x6783a8),
    (16858, 0xb0ff8c, 0x2e4cec),
    // 16986: Mode-entry notification for mode 5 (ModeManager). Handler not yet added.
    (16986, 0xb1b834, 0x45f57c),
    (16990, 0xb35d0c, 0x189b24),
    // 17096: LeaveNeighborhood (descriptive). Body: empty.
    (17096, 0xb46ea8, 0x1f9650),
    (17263, 0xb4b400, 0x615010),
    // 17274: OptionalIds: phase-4 request with two optional int64s. Its send path has no caller in
    // this build; answered by 20062.
    (17274, 0xb43b94, 0x4146a8),
    // 17337: purpose not established. Body: BE32 signed length + opaque bytes (-1 null).
    (17337, 0xb1e654, 0x5010d0),
    (17462, 0xb3a158, 0x615010),
    // 17534: Mode-entry notification for mode 4 (ModeManager). Handler not yet added.
    (17534, 0xb3c584, 0x615010),
    // 17556: One LogicLong. Never sent: the ctor is reached only from the message factory.
    (17556, 0xb3b510, 0x1945cc),
    // 17776: Empty. Never sent: the ctor is reached only from the message factory.
    (17776, 0xb40f98, 0x615010),
    // 17887: Boat leaderboard friends-tab request: friend account ids + optional own id;
    // client times out after ~30 s without a reply. Probable reply 23917.
    (17887, 0xb1a0f0, 0x18e768),
    // 17914: Empty. Never sent: the ctor is reached only from the message factory.
    (17914, 0xb3dce4, 0x615010),
    (17920, 0xb4af64, 0x198272),
    // 17970: FacebookLikesCountRequest: Asks the server for the own player's Facebook likes count
    // (stat TotalLikes, shown as 'Likes Count:' in the Facebook-gated row of the profile
    // statistics UI), sent only while that row's value is still unknown (-1).
    (17970, 0xb273e8, 0x2f783e),
    (18132, 0xb1316c, 0x461ee4),
    // 18167: DiscardNeighborhoodTaskType1: Confirming the discard of a type-1 neighbourhood task
    // (discard popup 0x65d44c, handler 0x625ea2) sends two ids and a task value; the other task
    // types send 12771.
    (18167, 0xb28144, 0x69ff0c),
    // 18322: never sent (constructed only by the message factory or not at all). Body: empty (0
    // bytes).
    (18322, 0xb47c10, 0x615010),
    // 18485: VisitPlayer: client->server visit request for mode 2. VInt selector, then BE64 target
    // account id (messages.rs).
    (18485, 0xb33a04, 0x339b3a),
    // 18569: purpose not established. Body: byte array A (BE32 len + bytes, -1 null) then byte
    // array B (same).
    (18569, 0xb3a500, 0x250d64),
    (18785, 0xb314ac, 0x389efa),
    // 19080: Client->server push-notification registration (push token). Sent only at level >= 5
    // (MinLevelForPushNotification in game_config.csv).
    (19080, 0xb20e94, 0x507b86),
    (19126, 0xb3c388, 0x715a8e),
    // 19214: Mode-entry notification for mode 6 (ModeManager). Handler not yet added.
    (19214, 0xb3fe3c, 0x615010),
    // 19249: SetReceiveFriendRequests: The friend-book receive-requests switch sends its new
    // on/off setting with an ID.
    (19249, 0xb15264, 0x1da822),
    // 19336: PhaseFourPing: fieldless phase-4 ping, sent while world+0x234 != 2. Answered by
    // 22151.
    (19336, 0xb10a28, 0x4499bc),
    // 19440: AnalyticEventMessage: Reports an analytics event and its JSON properties, including
    // but not limited to ad-status events.
    (19440, 0xb348bc, 0xc9850),
    // 19445: purpose not established. Body: bool hasId (bit-packed, always 1 on the wire);
    // LogicLong id (only if hasId) = clone of Derby-object G+0x60 or G+0x68, or a manager-derived
    // id (0x6bea5e / 0x1691d2).
    (19445, 0xb2d6d4, 0x38efa4),
    // 19446: never sent (constructed only by the message factory or not at all). Body: bool hasId
    // (bit-packed); if true LogicLong id (two BE32).
    (19446, 0xb23f84, 0x4891ea),
    // 19471: FriendTagSearch: Friend Book: user types '#tag' in the SearchField and the client
    // sends the parsed player id to look up that player.
    (19471, 0xb43a70, 0x104e50),
    // 19543: UnhideFriend: Requests unhiding the selected friend from the friend-book UI.
    (19543, 0xb3a1f0, 0x198272),
    (19597, 0xb14368, 0x595c78),
    // 19611: never sent (constructed only by the message factory or not at all). Body: empty.
    (19611, 0xb291a0, 0x5a91ae),
    (19797, 0xb2b184, 0xf9b1a),
    // 19838: FriendListRequest: empty client->server request. Sent once when the friend state is
    // 'none'; the reply is 26656.
    (19838, 0xb2210c, 0x5eff1c),
    // 20000: purpose not established. Body: BE32 signed length + raw bytes (-1 null).
    (20000, 0xb2c720, 0x6f1580),
    // 20062: OptionalIdsReply: reply that sets world+0x238=2 and releases the optional 17274 path.
    // Game-switch arm 0x54fb51.
    (20062, 0xb3d5fc, 0x5eb1ca),
    // 20069: GamecenterAccountBoundMessage: Reports a Game Center account-binding result, with
    // named timeout, authentication mismatch, and token-validation errors.
    (20069, 0xb0ff68, 0x6d5116),
    // 20100: ServerHello: login step 1 from the server. Verified against the session blob; the
    // client then sends Login (10101). Decoder 0xf1a70.
    (20100, 0xb41a8c, 0xf1a70),
    // 20103: StatusNotice: server status/error. Handler 0x550839 sets world phase 3 and picks one
    // of 18 messages by kind (catalogue.rs). This is the first of two factory rows for 20103; this
    // one has a body decoder.
    (20103, 0xb0f6ac, 0x213844),
    // 20103: Second factory row for 20103 (empty decoder). Which row the client uses is not
    // established.
    (20103, 0xb23704, 0x615010),
    // 20108: empty (0 bytes). Dropped by the game switch.
    (20108, 0xb22a14, 0x141c66),
    // 20162: NeighborhoodJoinFailed: Reports a neighborhood join failure and its reason,
    // optionally with a formatting parameter.
    (20162, 0xb36b68, 0x13a6e6),
    (20214, 0xb31f44, 0x4887e2),
    // 20227: ReceiveFriendRequestsState: Server state push for the local 'receive friend requests'
    // setting: the bool is stored to SoilSocialManager+0xe7, which the Friends Book settings row
    // renders as On/Off; the VInt is stored to hub+0x108 and its meaning is still unknown.
    (20227, 0xb27c18, 0x5f6296),
    // 20247: PlayerFollowerCountResponse: Returns a follower-related count for a farm in response
    // to a player-ID request.
    (20247, 0xb10f98, 0x124304),
    // 20316: FarmLikeStatusResponse: Answers farm-like status request 10993, resolving the HUD
    // like state when both IDs match.
    (20316, 0xb2c2b4, 0x425e82),
    // 20360: NeighborhoodInvitationFailed: Reports a neighbourhood invitation failure and displays
    // a reason-specific floater.
    (20360, 0xb32c70, 0x23bc92),
    (20415, 0xb28120, 0x4838a2),
    // 20599: BoatLeftReset: If the LogicLong matches the owner's current boat (owner+0x7fc, owner
    // state +0x14==2), sets that LogicBoat state to 5, clears its shared-crate list (+0x408) and
    // refreshes the HUD.
    (20599, 0xb477e4, 0x5e508e),
    // 20890: FriendListByKind: Delivers a kind-tagged list of friend entries to friend-manager
    // listeners, with kind 3 also updating an internal filtered list.
    (20890, 0xb4014c, 0x5854da),
    // 20982: AvatarStreamEntryFlagUpdate: Sets a flag on a matching avatar-stream game-log entry
    // and recalculates the manager count.
    (20982, 0xb116b8, 0x50d234),
    // 21086: NeighborhoodHudMessage: A nonzero value causes a gated neighborhood HUD or popup to
    // receive the message type and value.
    (21086, 0xb34220, 0x246e68),
    // 21309: Game-switch arm 0x54ff26; no behaviour recorded.
    (21309, 0xb30a28, 0x60d166),
    // 21395: FriendMetas: Delivers friend metadata for application to matching social and
    // neighborhood records.
    (21395, 0xb19d24, 0x579e0c),
    // 21404: FacebookAccountBoundMessage: Reports a Facebook account-binding result, with code 0
    // invoking a client object and codes 1 through 3 logging specific errors.
    (21404, 0xb13cb8, 0x5968aa),
    // 21444: ReportPlayerOrMessageResult: Displays one of five outcomes for a player or
    // neighborhood public-message report.
    (21444, 0xb2aae4, 0x1e763c),
    // 21608: Game-switch arm 0x5503c6: kind 0/1/2 branches that post events. Reaches no scene
    // transition.
    (21608, 0xb45b7c, 0x1d7f26),
    // 21738: OutOfSyncNotification: Signals an out-of-sync debugger event and sets a singleton
    // flag.
    (21738, 0xb29ce0, 0x615010),
    // 21817: FruitTreeRevived: Updates an eligible fruit tree on the matching loaded home to
    // revival state with the supplied helper identity.
    (21817, 0xb18134, 0x3a15a8),
    // 21823: purpose not established. Body: VInt count; count x (VInt flagsA; VInt fieldB;
    // LogicLong homeId); count -1 or >10000 = null.
    (21823, 0xb1a114, 0x5983d6),
    // 21876: NeighborhoodEditFailure: Nonzero neighborhood edit failure codes drive text or
    // description profanity feedback.
    (21876, 0xb3839c, 0x211baa),
    // 21895: NeighborhoodRecommendations: Provides neighborhood entries to the neighborhood
    // recommendation listing UI.
    (21895, 0xb2182c, 0x5d98ba),
    // 21901: Refill a stand on a visited farm (0x54f8ed).
    (21901, 0xb38578, 0x490c34),
    // 22011: FriendRelatedList: Updates a social manager with a list of FriendEntry records and a
    // boolean flag.
    (22011, 0xb34004, 0x6c3e7a),
    // 22151: PingReply: reply to 19336 that sets world+0x234=2. Game-switch arm 0x54fc84.
    (22151, 0xb38934, 0x658350),
    (22220, 0xb395ec, 0x11be5c),
    (22242, 0xb4af88, 0x20134c),
    (22326, 0xb473fc, 0x5e2d7a),
    // 22362: empty. Unhandled in this build (no switch case, no listener).
    (22362, 0xb32b64, 0x615010),
    // 22533: NeighborhoodRequestBoardUpdate: Delivers the neighbourhood request board's entry list
    // plus a cooldown (an int, kept as a float) to the request-board manager (global 0x39a384),
    // which forwards it to its observers.
    (22533, 0xb20040, 0x4148a8),
    // 22542: Game-switch arm 0x54ef00; no behaviour recorded.
    (22542, 0xb3db8c, 0x6d0ff6),
    // 22666: BoatSharedCrateCompleted: Gated by home identity, marks boat LOGIC crate crateIndex
    // completed, creates or updates the shared-crate record with helperId and notifies the manager
    // (listener label boatSharedCrateCompletedByPlayer).
    (22666, 0xb29360, 0x565bfa),
    // 22756: HelperList: Installs a FriendEntry list used by the helper bar and marks its request
    // state complete.
    (22756, 0xb37618, 0x2caa44),
    (22852, 0xb1a27c, 0x5c7530),
    (22879, 0xb31aec, 0x19d0a6),
    // 23066: Visited-shop purchase result, two optional IDs and six VInts.
    (23066, 0xb112b0, 0x490320),
    // 23173: RandomFarmVisitList: Selects one supplied ID randomly and initiates an OtherHome
    // visit.
    (23173, 0xb12608, 0x4fcc02),
    // 23460: RecoverLostFarmError: Status 4 displays a lost-farm recovery error when the
    // associated UI exists; other statuses are ignored here.
    (23460, 0xb18a38, 0x2d05f0),
    // 23549: HomeSync: reply to 13447 that sets world+0x230=2. Body: three count-prefixed lists
    // plus an int. Game-switch arm 0x550d76.
    (23549, 0xb28200, 0x588992),
    // 23591: FruitTreeReviveStarted: Server tells the home owner that a helper has started
    // reviving a dead fruit tree: finds the tree object by its int key (T+0x6c) in the home's tree
    // lists, and if its state word is 1 (ready/dead) sets T+0x64 = reviverId and state 2.
    (23591, 0xb268ec, 0x4bc05a),
    // 23594: DerbyTaskLog: Populates the neighbourhood derby task-log UI with two sections of
    // entries and two additional scalar values.
    (23594, 0xb1217c, 0x1a6db0),
    // 23597: BE32 unknown; bit-packed bool unknown. Dropped by the game switch.
    (23597, 0xb2d694, 0x195a7e),
    // 23631: Generic scene-setup arm (0x54ec35); no behaviour recorded.
    (23631, 0xb15a18, 0x47429e),
    // 23698: AvatarStreamEntryAdded: Adds one deduplicated neighborhood avatar-stream entry to the
    // game log if its manager exists.
    (23698, 0xb2630c, 0x4b43b2),
    // 23809: Own stand sold, index and buyer LogicLong.
    (23809, 0xb280fc, 0x4c77ce),
    (23899, 0xb2ab08, 0x3786f4),
    // 23917: BoatFriendsLeaderboard: Provides the boat friends leaderboard list to the active
    // game's leaderboard manager.
    (23917, 0xb24b70, 0x5f567c),
    (23933, 0xb3ba54, 0x466cd0),
    // 24285: Member next-Derby opt status: bool, member LogicLong, actor LogicLong.
    (24285, 0xb29384, 0x477110),
    // 24315: Empty. "Join request sent" floater; probably the reply to 18132.
    (24315, 0xb40714, 0x200ab6),
    // 24728: VInt kind (1 or 2) + string (notification object). Unhandled by this client build.
    (24728, 0xb227ec, 0x5b90ca),
    // 24855: 2x VInt. Dropped by the game switch (like 24878).
    (24855, 0xb46cc4, 0x49b44c),
    // 24878: empty. Dropped by the game switch.
    (24878, 0xb46ce8, 0x4fecd4),
    // 24979: NeighborhoodPassengerDelivered: When the neighbourhood popup is open, calls
    // LogicAvatarChangeListener::passengerDelivered(1) (listener slot +0xdc). 25362 reaches the
    // same callback unconditionally.
    (24979, 0xb12e98, 0x5cee22),
    // 25045: purpose not established. Body: LogicLong id; VInt value (id consumed by base decode,
    // only VInt reaches observers).
    (25045, 0xb21bc0, 0x9e574),
    // 25067: purpose not established. Body: bool present; if present: LogicLong id; string name;
    // string facebookId; string gamecenterId; VInt f0; VInt f4; VInt f1c; VInt f20.
    (25067, 0xb36d84, 0x21188a),
    // 25282: AvatarStreamEntryFlagged: GameLogManager finds the avatar stream entry by id, sets
    // its +0x18 flag, and recomputes an eligible-entry count.
    (25282, 0xb2001c, 0x63756c),
    // 25362: PassengerDelivered: Calls LogicAvatarChangeListener::passengerDelivered(1) (listener
    // slot +0xdc) without reading its id. 24979 reaches the same callback only while the
    // neighbourhood popup is open.
    (25362, 0xb1d2a4, 0x66e74a),
    // 25491: EntityBatch: count-capped list of 148-byte entities plus ints; the best farm-grid
    // shape. Handled on the listener path (0x607348), not the game switch.
    (25491, 0xb34af0, 0x71382a),
    // 25492: VInt scalar; VInt count (unsigned 0..1000 accepted, otherwise null); repeat count
    // times {three times [bool and, if true, LogicLong]; bytes; bool and, if true, three VInts;
    // LogicLong; VInt; VInt}. Unhandled in this build (no switch case, no listener).
    (25492, 0xb2f04c, 0x6c8128),
    // 25733: AvatarStreamPostResult: Reports an avatar stream posting result, adding an entry on
    // zero or displaying a neighborhood public-message-limit warning for result 1.
    (25733, 0xb19a3c, 0x6719b2),
    // 25886: BoatGlobalLeaderboard: Updates the global boat leaderboard ranking list.
    (25886, 0xb2aa0c, 0x534b22),
    // 25892: OtherDeviceConnected: server disconnect. Body: BE32 reason, then probably a string. Reason 1 =
    // another device is connecting (live-tested). Any other reason does not produce a disconnect.
    (25892, 0xb359c4, 0x2bd160),
    (25985, 0xb39f60, 0x1c5288),
    // 26008: NewsInboxEntries: Replaces the cached list of news inbox entries and refreshes the
    // open inbox UI.
    (26008, 0xb462c4, 0x4ecb50),
    // 26017: OwnHomeData: own farm/home payload. Game-switch arm 0x54f5b0. Certain all-zero body
    // lengths crash the client in this arm.
    (26017, 0xb12a88, 0x98514),
    // 26204: VInt unknown. Unhandled in this build (no switch case, no listener).
    (26204, 0xb0fa20, 0x570822),
    (26279, 0xb399b0, 0x691caa),
    // 26306: ManagerEvent: body is a single string/pair key, routed to global manager 0x1990c2.
    // Best farm-state candidate so far.
    (26306, 0xb39674, 0x565fd8),
    // 26339: LogicLong unknown (two BE32 words). Dropped by the game switch.
    (26339, 0xb1e0a4, 0xd0d40),
    (26359, 0xb383c0, 0x58e390),
    // 26513: NewsInboxBadgeCount: Sets the manager count used for the news inbox badge and resets
    // the request flag when positive.
    (26513, 0xb12dcc, 0xb9ba2),
    // 26650: TrainStationDataMessage: train station data. Decoder 0x545268. Game-switch arm
    // 0x54f19e.
    (26650, 0xb45038, 0x545268),
    // 26656: FriendListReply: friend list of FriendEntry records. An empty list is body 00. Game-
    // switch arm 0x5504bf.
    (26656, 0xb1fcfc, 0x186306),
    // 26697: SetUnbotifyEnabled: Forwards a server-provided boolean to the Unbotify Java manager
    // enable method.
    (26697, 0xb27770, 0x9b7f8),
    // 26742: NotifyOnBoatHelpRequestedMessage: Owner's boat crate crateIndex is shared: creates
    // the shared-crate record {crateIndex, b} if absent; if already present logs 'crate is already
    // shared' and refreshes UI.
    (26742, 0xb3abf4, 0x1151ca),
    // 26837: Stand sold with buyer and seller IDs; invokes the stand listener.
    (26837, 0xb397dc, 0x2c9f50),
    // 26950: AvatarStreamEntryUpdate: Single-entry upsert: the arm builds one stream-entry object
    // from the subtype and inserts/replaces it in the list manager at global 0x39b80c via
    // 0x4ce57e(manager, obj, 1, 1); no scene switch. Entries of type 4 with flags trigger
    // 0x2b8c16/0x6b88a2 side effects.
    (26950, 0xb47b38, 0x614fba),
    // 26968: NeighborhoodFullUpdate: Provides full neighborhood data to registered listeners and
    // conditionally updates retained header state.
    (26968, 0xb1c400, 0x5ca2b4),
    // 26973: NeighborhoodOnlineCount: Current number of online neighbours; stored on the global
    // HUD/neighbourhood object (+0x48) and shown in the Neighborhood chat header as '<ONLINE> of
    // <MAX> neighbors online' (TID_NEIGHBORHOOD_ONLINE_MEMBER_COUNT).
    (26973, 0xb27668, 0x1b349a),
    (27066, 0xb13b58, 0x4d7954),
    // 27105: Varint plus a named field with default 900000 ms. Minimal arm: one call (0x67aae6).
    (27105, 0xb33288, 0x19ae56),
    // 27171: NeighborhoodStreamEntries: Adds deduplicated neighborhood stream entries to the game
    // log.
    (27171, 0xb19368, 0x3cdcfc),
    (27458, 0xb28878, 0x5a0b56),
    // 27466: purpose not established. Body: VInt resultOrKind; VInt value.
    (27466, 0xb15240, 0x57d676),
    // 27491: NotifyVisitorsOnBoatHelpReceivedMessage: A neighbour helper finished the owner's
    // shared boat crate crateIndex: the existing shared-crate record gets helperId, the LOGIC
    // crate is flagged completed and the manager is notified.
    (27491, 0xb49810, 0x611d80),
    // 27508: PickUpPassengerResponseMessage: Reports a passenger-pickup outcome; code 1 displays
    // an already-picked warning.
    (27508, 0xb3b0a4, 0x6e9cd4),
    // 27554: AvatarStreamEntries: Server pushes a batch of neighbourhood/news stream entries
    // (AvatarStreamMessage family: join/kick/promote/derby/help events) that the client merges
    // into GameLogManager's stream list.
    (27554, 0xb47d54, 0x1a4258),
    // 27626: Game-switch arm 0x54f00d; no behaviour recorded.
    (27626, 0xb18274, 0x1eabf0),
    // 27996: HomeEntityUpdate: Server sends one home/farm entity update: the client finds the
    // existing entity in the home entity list by identity and replaces it (or removes it when
    // absent), then notifies listeners.
    (27996, 0xb1e4a4, 0x5615d4),
    (28004, 0xb189a4, 0x6d10d8),
    // 28054: DynamicAds: Server pushes dynamic advertising entries (image/link URLs and pre/post-
    // tap text) plus a second list of six-field entries, to the client's ad/promo manager.
    (28054, 0xb35908, 0x5fc984),
    // 28057: JoinNeighborhoodResponse: Reply to a neighbourhood join request: result 1-6 shows a
    // 'JOIN_FAILED' floater (full, not open, already member, level too low, avatar banned, join
    // not allowed until time), result 7 with the full neighbourhood entry shows success; any other
    // code shows generic error 0x2e.
    (28057, 0xb39b54, 0x69bc9a),
    (28185, 0xb1bf88, 0x3be34e),
    // 28328: MailListUpdate: Delivers mail entries into the client's mail manager and refreshes an
    // open popup.
    (28328, 0xb1a6e0, 0x32fa5a),
    // 28383: AIHomeData: visited AI farm ('Greg's Farm') payload. Shares the 26017 body layout.
    // Decoder 0xc1516, arm 0x54f836.
    (28383, 0xb1d2c8, 0xc1516),
    // 28430: Server->client single command. Encoder 0x4df4f6, decoder 0x11a37e. An accepted
    // command carrier; not yet confirmed as the own-farm turn reply.
    (28430, 0xb36898, 0x11a37e),
    // 28439: ReturnToHomeMode: Triggers a mode-manager transition, selecting mode 3 for selector 1
    // and mode 1 otherwise.
    (28439, 0xb11d48, 0x4ba850),
    (28557, 0xb44ea8, 0x360adc),
    // 28630: NeighborhoodInvitationSent: Acknowledges a successful neighborhood invitation and
    // displays Invitation sent when the HUD exists.
    (28630, 0xb14918, 0x6ba2fa),
    // 28708: RankingList: Delivers a ranking-entry list to registered ranking listeners and
    // changes listener state.
    (28708, 0xb3aa74, 0x6a229e),
    (28882, 0xb2ef74, 0x5e30da),
    // 28885: FriendOperationResult: A friend-related operation result conditionally adds or
    // forwards a FriendEntry through the social manager.
    (28885, 0xb23dac, 0xb9d40),
    // 29258: purpose not established. Body: LogicLong id (consumed, not passed); VInt value.
    (29258, 0xb27bf4, 0x5cd81e),
    // 29281: FriendEntryUpdated: A FriendEntry update is routed to the social manager, where entry
    // subtype selects collection or state changes and observers receive the entry.
    (29281, 0xb4939c, 0x18dfb8),
    // 29318: NeighborhoodRequestBoardList: Reply to 14275: replaces the request board's pending
    // list on manager 0x39a384, clears the +0x14 pending flag that 14275 set, and notifies
    // observers.
    (29318, 0xb31154, 0x455f10),
    // 29365: LogicLong; string(BE32 len); VInt x5; bool x4 (bit-packed); VInt. Dropped by the game
    // switch.
    (29365, 0xb19e6c, 0x11b0a2),
    // 29501: LoginOk: server accepts the login. Game-switch handler 0x5506a1 needs phase 2 and
    // world+0x278 set, then sets phase 4. Decoder 0x2021fe.
    (29501, 0xb39100, 0x2021fe),
    // 29506: purpose not established. Body: LogicLong X; LogicLong Y; VInt A; VInt B; VInt C.
    (29506, 0xb41078, 0x2fc76a),
    // 29545: FarmLikesCountUpdate: When the LogicLong matches the farm id from the shared farm-id
    // getter 0x62694c, stores the VInt at the open popup's +0xf0 and refreshes the UI (texts:
    // 'Farm Liked! Total Likes: <NUMBER>'), i.e. the farm's total-likes count; not a reply to
    // 17970.
    (29545, 0xb49f38, 0x31c674),
    // 29637: AccountSummary: player/account summary, applied as a list on the listener path (arm
    // 0x6074a6). Decoder 0x6e04c8.
    (29637, 0xb1ce30, 0x6e04c8),
    // 29748: SCIDAccountAlreadyBound: Server notice that the Supercell ID account is already
    // bound: the handler ignores the body and calls WVSCIDManager slot +0x50, which relays to Java
    // SupercellId.accountAlreadyBound().
    (29748, 0xb17950, 0xfd930),
    // 29950: OtherHomeData: visited home (another player's farm) payload, rendered from ai.json.
    // Decoder 0x171336 has no reader calls, so this catalogue entry may be wrong.
    (29950, 0xb17ebc, 0x171336),
    // 29997: SessionReady: tiny ack. Game-switch arm 0x5522c8 sets the game singleton's ready
    // flag; queued at login state 5. Decoder 0x6efdd0 reads nothing.
    (29997, 0xb2b724, 0x6efdd0),
];
