#[cfg(test)]
mod contract_vectors {
    use std::time::{Duration, UNIX_EPOCH};

    use http::StatusCode;
    use kakaotalk_bot::event::{Event, EventError, parse_dispatch};
    use kakaotalk_bot::model::{
        BasicCard, BotGroupKey, BotToken, BotUserKey, Button, ButtonAction, ButtonLayout,
        CALLBACK_TOKEN_TTL, CallbackToken, Carousel, CarouselCards, CarouselHeader, CommandList,
        CommerceCard, Component, ImageTitle, ItemCard, ItemCardHeader, ItemEntry, ItemHead,
        ItemListAlignment, ItemListSummary, KeyError, LimitError, Link, ListCard, ListItem,
        ListItemAction, MentionTarget, Mentions, Outputs, Profile, QuickReplies, QuickReply,
        SimpleImage, SimpleText, SkillResponse, TextCard, Thumbnail, TokenError, UtteranceRequest,
        UtteranceType, ValidationError, limits,
    };
    use kakaotalk_bot::wire::{
        DEFAULT_API_BASE_URL, DecodeError, MAX_RESPONSE_BODY_BYTES, RejectionKind, UnknownOutcome,
        build_callback_request, build_get_commands_request, build_get_guide_request,
        build_send_message_request, build_update_commands_request, build_update_guide_request,
        decode_commands_response, decode_error_response, decode_guide_response,
        decode_send_response,
    };
    use serde_json::{Map, Value, json};

    fn load_fixture(raw: &str) -> Value {
        serde_json::from_str(raw).expect("valid fixture JSON")
    }

    fn json_bytes(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).expect("serialize fixture")
    }

    #[test]
    fn callback_request_matches_vector_and_marks_headers_sensitive() {
        let vectors = load_fixture(include_str!("../testdata/rest_requests.json"));
        let bot_token = BotToken::new("bot-secret").expect("valid bot token");
        let cb_token = CallbackToken::restore("cb-secret", UNIX_EPOCH).expect("valid cb token");

        let cb_req = build_callback_request(
            DEFAULT_API_BASE_URL,
            &bot_token,
            &cb_token,
            &SkillResponse::simple_text("처리가 완료되었습니다."),
        )
        .expect("build callback request");
        assert_eq!(cb_req.uri(), "https://kapi.kakao.com/v1/bot/callback");
        assert!(
            cb_req.headers()["authorization"].is_sensitive()
                && cb_req.headers()["x-bot-callback-token"].is_sensitive()
        );
        let debug_headers = format!("{:?}", cb_req.headers());
        assert!(!debug_headers.contains("bot-secret") && !debug_headers.contains("cb-secret"));
        let cb_json: Value = serde_json::from_slice(cb_req.body()).expect("valid json");
        assert_eq!(cb_json, vectors["callback_request"]);
    }

    #[test]
    fn send_message_request_matches_vector() {
        let vectors = load_fixture(include_str!("../testdata/rest_requests.json"));
        let bot_token = BotToken::new("bot-secret").expect("valid bot token");
        let group_key = BotGroupKey::new("grp456").expect("valid group key");
        let send_req = build_send_message_request(
            DEFAULT_API_BASE_URL,
            &bot_token,
            &group_key,
            &SkillResponse::simple_text("안녕하세요!"),
        )
        .expect("build send request");
        assert_eq!(send_req.uri(), "https://kapi.kakao.com/v1/bot/send_message");
        let send_json: Value = serde_json::from_slice(send_req.body()).expect("valid json");
        assert_eq!(send_json, vectors["send_message_request"]);
    }

    #[test]
    fn mention_skill_response_matches_vector() {
        let vectors = load_fixture(include_str!("../testdata/rest_requests.json"));
        let mut mentions = Mentions::new();
        for (key, id) in [
            ("user1", "123abc456def789ghi"),
            ("user2", "234b5c6d7e8f9g0h1i2j3k4l"),
            ("user3", "345c6d7e8f9g0h1i2j3k4l5m"),
        ] {
            let user_key = BotUserKey::new(id).expect("valid user key");
            mentions
                .insert(key, MentionTarget::bot_user_key(user_key))
                .expect("within mention limit");
        }
        let text = format!(
            "🚀 주간 리더보드\n * 1위: {}: 210점\n * 2위: {}: 110점\n * 3위: {}: 70점",
            MentionTarget::placeholder("user1"),
            MentionTarget::placeholder("user2"),
            MentionTarget::placeholder("user3"),
        );
        let response = SkillResponse::simple_text(text).with_mentions(mentions);
        assert_eq!(
            serde_json::to_value(&response).expect("serialize mention"),
            vectors["mention_skill_response"]
        );
    }

    #[test]
    fn commands_and_guide_requests_match_vectors() {
        let vectors = load_fixture(include_str!("../testdata/rest_requests.json"));
        let bot_token = BotToken::new("bot-secret").expect("valid bot token");
        let commands = CommandList::try_from_vec(vec![
            UtteranceRequest::new("도움말", None),
            UtteranceRequest::new("상담원 연결", Some("상담원과 연결합니다.".to_owned())),
        ])
        .expect("within command limit");

        let cmd_req = build_update_commands_request(DEFAULT_API_BASE_URL, &bot_token, &commands)
            .expect("build commands update");
        let cmd_json: Value = serde_json::from_slice(cmd_req.body()).expect("valid json");
        assert_eq!(cmd_json, vectors["update_commands_request"]);

        let guide_req = build_update_guide_request(
            DEFAULT_API_BASE_URL,
            &bot_token,
            "안녕하세요! 저는 카카오 챗봇입니다.",
        )
        .expect("build guide update");
        let guide_json: Value = serde_json::from_slice(guide_req.body()).expect("valid json");
        assert_eq!(guide_json, vectors["update_guide_request"]);

        let get_cmd = build_get_commands_request("https://kapi.kakao.com/", &bot_token)
            .expect("build get commands");
        assert_eq!(get_cmd.uri(), "https://kapi.kakao.com/v1/bot/commands");
        let get_guide = build_get_guide_request("https://kapi.kakao.com/", &bot_token)
            .expect("build get guide");
        assert_eq!(get_guide.uri(), "https://kapi.kakao.com/v1/bot/guide");
    }

    #[test]
    fn send_receipt_vectors_decode_full_and_partial() {
        let vectors = load_fixture(include_str!("../testdata/rest_responses.json"));
        let full = decode_send_response(StatusCode::OK, &json_bytes(&vectors["send_success"]))
            .expect("decode send success");
        assert!(full.is_complete() && !full.has_failures());
        assert_eq!(full.total, 1);

        let partial = decode_send_response(StatusCode::OK, &json_bytes(&vectors["send_partial"]))
            .expect("decode partial");
        assert!(!partial.is_complete() && partial.has_failures());
        assert_eq!((partial.total, partial.sent, partial.failed), (3, 2, 1));
    }

    #[test]
    fn commands_and_guide_responses_decode() {
        let vectors = load_fixture(include_str!("../testdata/rest_responses.json"));
        let cmds =
            decode_commands_response(StatusCode::OK, &json_bytes(&vectors["commands_update"]))
                .expect("decode commands");
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].utterance_type, UtteranceType::Text);
        assert_eq!(cmds[0].description, None);
        assert_eq!(cmds[1].button_name, "상담원 연결");

        let guide = decode_guide_response(StatusCode::OK, &json_bytes(&vectors["guide_update"]))
            .expect("decode guide");
        assert_eq!(
            guide.updated_at.as_deref(),
            Some("2024-03-10T15:30:00+09:00")
        );
    }

    fn assert_error_vector(
        vectors: &Value,
        name: &str,
        status: StatusCode,
        expected: (i32, RejectionKind, bool),
    ) {
        let err = decode_error_response(status, &json_bytes(&vectors[name]));
        let DecodeError::Rejected(rejected) = err else {
            panic!("expected Rejected for {name}");
        };
        assert_eq!((rejected.code, rejected.kind), (expected.0, expected.1));
        if expected.2 {
            let extras = rejected.extras.expect("extras present");
            assert_eq!(extras.code.as_deref(), Some("10001"));
            assert_eq!(extras.message.as_deref(), Some("유효하지 않은 앱입니다."));
        }
    }

    #[test]
    fn rest_error_vectors_classify_and_preserve_extras() {
        let vectors = load_fixture(include_str!("../testdata/rest_errors.json"));
        let cases = [
            (
                "invalid_bot",
                StatusCode::BAD_REQUEST,
                (-873, RejectionKind::InvalidBot, false),
            ),
            (
                "command_error_numeric_extras",
                StatusCode::BAD_REQUEST,
                (-872, RejectionKind::ApiFailure, true),
            ),
            (
                "message_error_string_extras",
                StatusCode::BAD_REQUEST,
                (-870, RejectionKind::ApiFailure, true),
            ),
            (
                "callback_token_spent",
                StatusCode::BAD_REQUEST,
                (-881, RejectionKind::CallbackTokenSpent, false),
            ),
            (
                "quota_exceeded",
                StatusCode::BAD_REQUEST,
                (-10, RejectionKind::QuotaExceeded, false),
            ),
            (
                "unauthorized",
                StatusCode::UNAUTHORIZED,
                (-401, RejectionKind::Unauthorized, false),
            ),
            (
                "unclassified_error",
                StatusCode::SERVICE_UNAVAILABLE,
                (-9798, RejectionKind::Unclassified, false),
            ),
        ];
        for (name, status, expected) in cases {
            assert_error_vector(&vectors, name, status, expected);
        }
    }

    #[test]
    fn unknown_and_oversized_responses_classify_as_outcome_unknown() {
        let no_code = decode_error_response(StatusCode::BAD_GATEWAY, b"<html>502</html>");
        assert!(matches!(
            no_code,
            DecodeError::OutcomeUnknown(UnknownOutcome::UnexpectedResponse { .. })
        ));
        let oversized = vec![b' '; MAX_RESPONSE_BODY_BYTES + 1];
        let too_big = decode_send_response(StatusCode::OK, &oversized);
        assert!(matches!(
            too_big,
            Err(DecodeError::OutcomeUnknown(
                UnknownOutcome::BodyTooLarge { .. }
            ))
        ));
    }

    #[test]
    fn all_documented_rejection_codes_map_correctly() {
        let mappings = [
            (-1, RejectionKind::Internal),
            (-2, RejectionKind::InvalidRequest),
            (-10, RejectionKind::QuotaExceeded),
            (-401, RejectionKind::Unauthorized),
            (-870, RejectionKind::ApiFailure),
            (-871, RejectionKind::ApiFailure),
            (-872, RejectionKind::ApiFailure),
            (-873, RejectionKind::InvalidBot),
            (-874, RejectionKind::TooManyCommands),
            (-875, RejectionKind::DuplicateCommand),
            (-876, RejectionKind::InvalidGroupKey),
            (-877, RejectionKind::NotChannelFriend),
            (-878, RejectionKind::InvalidBubble),
            (-879, RejectionKind::NotificationsOff),
            (-880, RejectionKind::BotNotInRoom),
            (-881, RejectionKind::CallbackTokenSpent),
            (-9999, RejectionKind::Unclassified),
        ];
        for (code, expected) in mappings {
            assert_eq!(RejectionKind::from_code(code), expected);
        }
    }

    #[test]
    fn message_create_events_parse_gateway_and_webhook_forms() {
        let vectors = load_fixture(include_str!("../testdata/events.json"));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let gw = parse_dispatch(&json_bytes(&vectors["gateway_message_create"]), now)
            .expect("parse gateway message");
        assert_eq!(gw.sequence, Some(1));
        let Event::MessageCreate(msg) = gw.event else {
            panic!("expected MessageCreate");
        };
        assert_eq!(
            (msg.id, msg.timestamp.as_str()),
            (558_185_822_630_215_770, "2026-06-09T12:34:56.789Z")
        );
        let token = msg.callback_token.expect("callback token present");
        assert_eq!(
            (token.expose(), token.expires_at()),
            ("cb_token_xxx", now + CALLBACK_TOKEN_TTL)
        );
        assert!(
            !token.is_expired_at(now + Duration::from_secs(299))
                && token.is_expired_at(now + Duration::from_secs(300))
        );

        let wh = parse_dispatch(&json_bytes(&vectors["webhook_message_create"]), now)
            .expect("parse webhook message");
        assert_eq!(wh.sequence, None);
    }

    #[test]
    fn room_lifecycle_events_parse() {
        let vectors = load_fixture(include_str!("../testdata/events.json"));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let entrance = parse_dispatch(&json_bytes(&vectors["entrance"]), now).expect("entrance");
        assert!(
            matches!(entrance.event, Event::Entrance(ref e) if e.params["source"] == "invite_card")
        );
        let join = parse_dispatch(&json_bytes(&vectors["chat_join"]), now).expect("chat_join");
        assert!(matches!(join.event, Event::ChatJoin(_)));
        let leave = parse_dispatch(&json_bytes(&vectors["leave"]), now).expect("leave");
        assert!(matches!(leave.event, Event::Leave(_)));
    }

    #[test]
    fn reward_event_parses() {
        let vectors = load_fixture(include_str!("../testdata/events.json"));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let reward = parse_dispatch(&json_bytes(&vectors["ad_reward"]), now).expect("ad_reward");
        assert!(matches!(reward.event, Event::AdReward(ref a) if a.params["rewardId"] == "rw_1"));
    }

    #[test]
    fn unrecognized_and_bad_opcode_events_behave_as_specified() {
        let vectors = load_fixture(include_str!("../testdata/events.json"));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let unknown = parse_dispatch(&json_bytes(&vectors["unrecognized"]), now).expect("unknown");
        assert!(
            matches!(unknown.event, Event::Unrecognized { ref kind, .. } if kind == "FUTURE_EVENT")
        );
        let bad_op = parse_dispatch(br#"{"op":10,"d":{}}"#, now);
        assert!(matches!(
            bad_op,
            Err(EventError::UnexpectedOpcode { actual: 10 })
        ));
    }

    #[test]
    fn tokens_and_keys_redact_and_reject_invalid_values() {
        let secret = BotToken::new("super-secret-value").expect("valid");
        assert!(!format!("{secret:?}").contains("super-secret-value"));
        assert_eq!(BotToken::new("   "), Err(TokenError::Empty));
        assert_eq!(
            BotToken::new("bad\r\ntoken"),
            Err(TokenError::InvalidHeaderCharacters)
        );
        assert_eq!(
            BotToken::new("토큰"),
            Err(TokenError::InvalidHeaderCharacters)
        );
        let cb = CallbackToken::restore("cb-secret-value", UNIX_EPOCH).expect("valid");
        assert!(!format!("{cb:?}").contains("cb-secret-value"));
        assert_eq!(
            BotGroupKey::new(""),
            Err(KeyError::Empty {
                kind: "botGroupKey"
            })
        );
        assert_eq!(
            BotUserKey::new("  "),
            Err(KeyError::Empty { kind: "botUserKey" })
        );
    }

    #[test]
    fn null_params_invalid_base_url_and_empty_mentions_behave_cleanly() {
        let raw_null_params = br#"{"op":0,"t":"ENTRANCE","d":{"botGroupKey":"g1","inviter":{"botUserKey":"u1"},"params":null,"timestamp":"2026-06-09T12:34:56Z"}}"#;
        let parsed = parse_dispatch(raw_null_params, UNIX_EPOCH).expect("null params ok");
        assert!(matches!(parsed.event, Event::Entrance(ref e) if e.params.is_empty()));

        let token = BotToken::new("bot-secret").expect("token");
        assert!(build_get_guide_request("not-a-url", &token).is_err());
        assert!(build_get_guide_request("https://kapi.kakao.com?x=1", &token).is_err());

        let mut mentions = Mentions::new();
        mentions
            .insert(
                "u",
                MentionTarget::bot_user_key(BotUserKey::new("u1").expect("u")),
            )
            .expect("insert");
        let cleared = SkillResponse::simple_text("hi")
            .with_mentions(mentions)
            .with_mentions(Mentions::new());
        let encoded = serde_json::to_value(&cleared).expect("json");
        assert!(encoded.get("extra").is_none());
    }

    #[test]
    fn bounded_outputs_and_quick_replies_enforce_limits() {
        assert!(matches!(
            Outputs::try_from_vec(vec![]),
            Err(LimitError::TooFew { .. })
        ));
        let too_many_out =
            vec![Component::SimpleText(SimpleText::new("a")); limits::MAX_OUTPUTS + 1];
        assert!(matches!(
            Outputs::try_from_vec(too_many_out),
            Err(LimitError::TooMany { .. })
        ));
        let too_many_qr = vec![QuickReply::message("q", "q"); limits::MAX_QUICK_REPLIES + 1];
        assert!(matches!(
            QuickReplies::try_from_vec(too_many_qr),
            Err(LimitError::TooMany { .. })
        ));
    }

    #[test]
    fn bounded_mentions_and_commands_enforce_limits() {
        let mut mentions = Mentions::new();
        for idx in 0..limits::MAX_MENTIONS {
            let user = BotUserKey::new(format!("u{idx}")).expect("user");
            mentions
                .insert(format!("k{idx}"), MentionTarget::bot_user_key(user))
                .expect("within limit");
        }
        let overflow = BotUserKey::new("overflow").expect("user");
        assert!(matches!(
            mentions.insert("overflow", MentionTarget::bot_user_key(overflow)),
            Err(LimitError::TooMany { .. })
        ));
        let bypass = SkillResponse::simple_text("hi")
            .with_extra_field("mentions", serde_json::json!({"k": {"type": "botUserKey"}}));
        assert_eq!(
            bypass.validate(),
            Err(ValidationError::ReservedExtraField { key: "mentions" })
        );
        let too_many_cmds = vec![UtteranceRequest::new("cmd", None); limits::MAX_COMMANDS + 1];
        assert!(matches!(
            CommandList::try_from_vec(too_many_cmds),
            Err(LimitError::TooMany { .. })
        ));
    }

    fn sample_thumbnail() -> Thumbnail {
        Thumbnail {
            image_url: "https://example.com/img.png".to_owned(),
            link: Some(Link {
                mobile: Some("https://m.example.com".to_owned()),
                pc: None,
                web: Some("https://example.com".to_owned()),
            }),
            fixed_ratio: Some(true),
            alt_text: Some("thumbnail".to_owned()),
        }
    }

    fn sample_basic_card() -> BasicCard {
        BasicCard {
            title: "기본".to_owned(),
            description: "설명".to_owned(),
            thumbnail: sample_thumbnail(),
            buttons: vec![
                Button::message("말하기", "안녕"),
                Button::web_link("열기", "https://example.com"),
                Button::phone("전화", "010-0000-0000"),
                Button::new("공유", ButtonAction::Share),
            ],
            button_layout: Some(ButtonLayout::Vertical),
        }
    }

    fn sample_item_card(header: ItemCardHeader) -> ItemCard {
        ItemCard {
            item_list: vec![ItemEntry {
                title: "가격".to_owned(),
                description: "1,000원".to_owned(),
            }],
            title: "아이템".to_owned(),
            description: "상세".to_owned(),
            header,
            image_title: Some(ImageTitle {
                title: "이미지 제목".to_owned(),
                description: None,
                image_url: Some("https://example.com/t.png".to_owned()),
            }),
            item_list_alignment: Some(ItemListAlignment::Right),
            item_list_summary: Some(ItemListSummary {
                title: "합계".to_owned(),
                description: "1,000원".to_owned(),
            }),
            thumbnail: Some(sample_thumbnail()),
            buttons: vec![],
            button_layout: None,
        }
    }

    #[test]
    fn all_eight_bubble_components_roundtrip_json() {
        let basic = sample_basic_card();
        let list = ListCard {
            header: ListItem::new("헤더"),
            items: vec![ListItem {
                title: "항목".to_owned(),
                image_url: None,
                link: None,
                description: Some("설명".to_owned()),
                message_text: Some("선택".to_owned()),
                extra: Some(Map::from_iter([("k".to_owned(), json!(1))])),
                action: Some(ListItemAction::Message),
            }],
            buttons: vec![],
            button_layout: Some(ButtonLayout::Horizontal),
        };
        let all = [
            Component::SimpleText(SimpleText::new("hello")),
            Component::SimpleImage(
                SimpleImage::new("https://example.com/a.png").with_alt_text("a"),
            ),
            Component::TextCard(TextCard {
                title: "텍스트".to_owned(),
                description: "본문".to_owned(),
                buttons: vec![Button::new("도움말", ButtonAction::Guide)],
                button_layout: None,
            }),
            Component::BasicCard(basic.clone()),
            Component::CommerceCard(CommerceCard::won(
                10_000,
                sample_thumbnail(),
                vec![Button::new("초대", ButtonAction::Invite)],
            )),
            Component::ListCard(list),
            Component::ItemCard(sample_item_card(ItemCardHeader::Head(ItemHead {
                title: "헤드".to_owned(),
            }))),
            Component::Carousel(Carousel {
                cards: CarouselCards::BasicCard(vec![basic]),
                header: Some(CarouselHeader {
                    title: "커버".to_owned(),
                    description: "설명".to_owned(),
                    thumbnail: sample_thumbnail(),
                }),
            }),
        ];
        for component in all {
            let encoded = serde_json::to_value(&component).expect("serialize");
            let decoded: Component = serde_json::from_value(encoded).expect("deserialize");
            assert_eq!(decoded, component);
        }
    }

    #[test]
    fn item_card_profile_header_is_mutually_exclusive_with_head() {
        let card = sample_item_card(ItemCardHeader::Profile(Profile {
            nickname: "bot".to_owned(),
            image_url: "https://example.com/p.png".to_owned(),
        }));
        let encoded = serde_json::to_value(&card).expect("serialize");
        assert!(encoded.get("profile").is_some());
        assert!(encoded.get("head").is_none());
    }

    #[test]
    fn empty_callback_token_string_parses_as_absent() {
        let raw = br#"{"op":0,"t":"MESSAGE_CREATE","d":{"id":1,"content":"hi","timestamp":"2026-06-09T12:34:56Z","isChannelChatroom":false,"botGroupKey":"g1","botUserKey":"u1","callbackToken":""}}"#;
        let parsed = parse_dispatch(raw, UNIX_EPOCH).expect("empty callbackToken ok");
        let Event::MessageCreate(msg) = parsed.event else {
            panic!("expected MessageCreate");
        };
        assert!(msg.callback_token.is_none());
    }

    #[test]
    fn skill_response_validation_enforces_official_limits() {
        let too_long = SkillResponse::simple_text("a".repeat(limits::SIMPLE_TEXT_MAX_CHARS + 1));
        assert!(matches!(
            too_long.validate(),
            Err(ValidationError::TextTooLong {
                field: "simpleText.text",
                ..
            })
        ));

        let invalid_carousel_header =
            SkillResponse::new(Outputs::single(Component::Carousel(Carousel {
                cards: CarouselCards::TextCard(vec![TextCard {
                    title: "t".to_owned(),
                    description: "d".to_owned(),
                    buttons: vec![Button::share("공유")],
                    button_layout: None,
                }]),
                header: Some(CarouselHeader {
                    title: "h".to_owned(),
                    description: "d".to_owned(),
                    thumbnail: sample_thumbnail(),
                }),
            })));
        assert!(matches!(
            invalid_carousel_header.validate(),
            Err(ValidationError::UnsupportedCarouselHeader {
                carousel_type: "textCard"
            })
        ));
    }

    #[test]
    fn skill_response_validation_enforces_chatroom_rules_and_transient_errors() {
        let channel_only_carousel =
            SkillResponse::new(Outputs::single(Component::Carousel(Carousel {
                cards: CarouselCards::TextCard(vec![TextCard {
                    title: "t".to_owned(),
                    description: "d".to_owned(),
                    buttons: vec![Button::share("공유")],
                    button_layout: None,
                }]),
                header: None,
            })));
        assert!(channel_only_carousel.validate_for_chatroom(true).is_ok());
        assert!(matches!(
            channel_only_carousel.validate_for_chatroom(false),
            Err(ValidationError::UnsupportedInChatroom {
                feature: "carousel"
            })
        ));

        let group_only_btn = SkillResponse::new(Outputs::single(Component::TextCard(TextCard {
            title: "t".to_owned(),
            description: "d".to_owned(),
            buttons: vec![Button::invite("초대"), Button::guide("도움말")],
            button_layout: Some(ButtonLayout::Horizontal),
        })));
        assert!(group_only_btn.validate_for_chatroom(false).is_ok());
        assert!(matches!(
            group_only_btn.validate_for_chatroom(true),
            Err(ValidationError::UnsupportedInChatroom {
                feature: "button.action.invite"
            })
        ));
    }

    #[test]
    fn rejection_kind_classifies_transient_codes() {
        assert!(RejectionKind::Internal.is_transient());
        assert!(RejectionKind::QuotaExceeded.is_transient());
        assert!(!RejectionKind::CallbackTokenSpent.is_transient());
    }

    #[test]
    fn inconsistent_receipts_are_unknown() {
        for (total, sent, failed) in [(2, 1, 0), (1, 2, 0), (0, u32::MAX, 1)] {
            let body =
                json_bytes(&json!({"totalCount":total,"sendCount":sent,"errorCount":failed}));
            assert!(matches!(
                decode_send_response(StatusCode::OK, &body),
                Err(DecodeError::OutcomeUnknown(_))
            ));
        }
    }

    #[test]
    fn endpoint_rejects_credentials_and_fragments() {
        let token = BotToken::new("fixture").expect("valid token");
        for url in [
            "https://example.org/path#fragment",
            "https://name:fixture@example.org",
        ] {
            assert!(build_get_guide_request(url, &token).is_err());
        }
    }

    #[test]
    fn diagnostic_formatting_omits_untrusted_response_data() {
        for raw in [
            br#"{"code":-870,"msg":"fixture-secret","extras":{"message":"fixture-secret"}}"#
                .as_slice(),
            br#"{"session_id":"fixture-secret"}"#,
            b"fixture-secret",
        ] {
            let error = decode_error_response(StatusCode::BAD_REQUEST, raw);
            assert!(!format!("{error} {error:?}").contains("fixture-secret"));
        }
        let invalid = decode_send_response(
            StatusCode::OK,
            br#"{"totalCount":"fixture-secret","sendCount":0,"errorCount":0}"#,
        )
        .expect_err("invalid receipt");
        assert!(!format!("{invalid} {invalid:?}").contains("fixture-secret"));
    }

    #[test]
    fn dispatch_debug_omits_untyped_payloads() {
        let raw = br#"{"op":0,"t":"FUTURE","d":{"callbackToken":"fixture-secret"}}"#;
        let dispatch = parse_dispatch(raw, UNIX_EPOCH).expect("valid event");
        assert!(!format!("{dispatch:?}").contains("fixture-secret"));
        let Event::Unrecognized { data, .. } = dispatch.event else {
            panic!("unknown event")
        };
        assert_eq!(data["callbackToken"], "fixture-secret");
    }

    #[test]
    fn token_clones_share_the_same_zeroizing_allocation() {
        let token = BotToken::new(String::from("fixture-token")).expect("valid");
        let cloned = token.clone();
        assert!(std::ptr::eq(token.expose(), cloned.expose()));
    }

    #[test]
    fn malformed_events_do_not_format_input_values() {
        let error =
            parse_dispatch(br#"{"op":"fixture-secret"}"#, UNIX_EPOCH).expect_err("invalid opcode");
        assert!(!format!("{error} {error:?}").contains("fixture-secret"));
        let source = std::error::Error::source(&error).expect("JSON source");
        assert!(!format!("{source}").contains("fixture-secret"));
    }

    #[test]
    fn carousel_item_card_fields_apply_to_all_items() {
        let card = sample_item_card(ItemCardHeader::Head(ItemHead {
            title: "head".to_owned(),
        }));
        let mut other = card.clone();
        other.image_title = None;
        let carousel = Component::Carousel(Carousel {
            header: Some(CarouselHeader {
                title: "cover".to_owned(),
                description: String::new(),
                thumbnail: Thumbnail::new("https://example.org/cover"),
            }),
            cards: CarouselCards::ItemCard(vec![card, other]),
        });
        assert!(carousel.validate().is_err());
    }

    #[test]
    fn lifecycle_debug_omits_free_form_params() {
        for name in ["entrance", "ad_reward"] {
            let mut raw = load_fixture(include_str!("../testdata/events.json"))[name].clone();
            raw["d"]["params"] = json!({"callbackToken":"fixture-secret"});
            let event = parse_dispatch(&json_bytes(&raw), UNIX_EPOCH)
                .expect("valid dispatch")
                .event;
            assert!(!format!("{event:?}").contains("fixture-secret"));
        }
    }
}
