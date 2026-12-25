use super::*;
use crate::ipc::{answer, answer_with, asked, emit, let_time_pass, press_back, refuse, reset, show};

fn item(id: &str, installed: bool, active: bool) -> CatalogItem {
    CatalogItem {
        id: id.into(),
        name: id.to_uppercase(),
        description: String::new(),
        size_bytes: 1_000_000_000,
        min_ram_gb: 4,
        license: "mit".into(),
        fit: Fit::Recommended,
        ram_percent: 25.0,
        installed,
        active,
        tool_calling: ToolCalling::Native,
        found: false,
    }
}

/// The core's list of models. Names ending in `*` are installed, and in `**` also active.
fn catalog(models: &[&str]) {
    let models = models
        .iter()
        .map(|m| item(m.trim_end_matches('*'), m.ends_with('*'), m.ends_with("**")))
        .collect::<Vec<_>>();
    answer("catalog_list", Catalog { ram_bytes: 4_000_000_000, models });
}

fn message(id: &str, role: Role, content: &str) -> Message {
    Message { id: id.into(), role, content: content.into(), stopped: false, created_at: 0, tool: None }
}

fn chat(id: &str, agent_id: Option<&str>, skill_id: Option<&str>) -> ConversationSummary {
    ConversationSummary {
        id: id.into(),
        title: id.into(),
        last_message: String::new(),
        updated_at: 0,
        agent_id: agent_id.map(Into::into),
        skill_id: skill_id.map(Into::into),
    }
}

fn agent(id: &str, model_id: Option<&str>) -> Agent {
    let model_id = model_id.map(Into::into);
    Agent { id: id.into(), fields: AgentFields { name: id.into(), model_id, ..Default::default() } }
}

fn skill(id: &str, model_id: Option<&str>) -> Skill {
    let preferred_model = model_id.map(Into::into);
    Skill { id: id.into(), fields: SkillFields { name: id.into(), preferred_model, ..Default::default() } }
}

fn download(id: &str, state: DownloadState) -> Download {
    Download {
        model_id: id.into(),
        state,
        bytes_done: 0,
        bytes_total: 100,
        bytes_per_sec: 0.0,
        background: false,
        error: None,
    }
}

fn settings() -> Settings {
    Settings {
        system_prompt: String::new(),
        temperature: 0.7,
        max_tokens: 1024,
        wifi_only: true,
        theme: Theme::System,
    }
}

fn token(message_id: &str, text: &str) {
    emit(EVENT_TOKEN, TokenEvent { message_id: message_id.into(), text: text.into() });
}

fn done(message_id: &str) {
    let message_id = message_id.into();
    let event =
        DoneEvent { message_id, prompt_tokens: 1, output_tokens: 1, tokens_per_sec: 1.0, stopped: false };
    emit(EVENT_DONE, event);
}

fn broken() -> AppError {
    AppError::new(ErrorCode::Internal, "It broke.")
}

/// The app after its start, with these models and unfinished downloads.
fn app_with(models: &[&str], downloads: &[Download]) -> Model {
    reset();
    answer("engine_state", EngineState { status: EngineStatus::Ready, error: None });
    answer("settings_get", settings());
    answer("downloads_list", downloads);
    for list in ["tools_list", "skills_list", "agents_list", "conversations_list", "messages_list"] {
        answer(list, [(); 0]);
    }
    for command in ["app_hide", "app_visible", "chat_stop", "tool_confirm"] {
        answer(command, ());
    }
    catalog(models);
    let model = Model::new();
    spawn_local(model.start());
    model
}

fn app() -> Model {
    app_with(&["a**", "b*", "c"], &[])
}

fn screen(app: Model) -> Screen {
    app.screen.get_untracked()
}

fn error(app: Model) -> Option<String> {
    app.error.get_untracked().map(|e| e.message)
}

fn texts(app: Model) -> Vec<String> {
    app.messages.get_untracked().into_iter().map(|m| m.content).collect()
}

fn reply(app: Model) -> Reply {
    app.reply.get_untracked().expect("a reply being written")
}

/// Sends a message to a new chat `c1`, whose reply is `m1`.
fn send(app: Model) {
    answer("chat_send", SendReceipt { conversation_id: "c1".into(), message_id: "m1".into() });
    answer("messages_list", [message("u1", Role::User, "Hi")]);
    app.send("Hi".into());
}

// Getting around

#[test]
fn the_first_screen_depends_on_what_is_on_the_phone() {
    assert_eq!(screen(app_with(&["a"], &[])), Screen::Welcome);
    assert_eq!(screen(app()), Screen::Chat);

    let app = app_with(&["a"], &[download("a", DownloadState::Paused)]);
    assert_eq!((screen(app), app.fetching.get_untracked()), (Screen::Download, "a".into()));
    // The download goes on while the user looks around.
    app.back();
    assert_eq!(screen(app), Screen::Chat);

    // With a model to chat with, an unfinished download can wait.
    assert_eq!(screen(app_with(&["a**", "b"], &[download("b", DownloadState::Paused)])), Screen::Chat);
}

#[test]
fn back_returns_the_way_the_user_came() {
    let app = app();
    app.drawer.set(true);
    app.go(Screen::Settings);
    assert!(!app.drawer.get_untracked());
    app.go(Screen::About);
    app.error.set(Some(broken()));
    app.back();
    assert_eq!((screen(app), error(app)), (Screen::Settings, None));
    app.back();
    app.back();
    assert_eq!(screen(app), Screen::Chat);
}

#[test]
fn the_back_button_closes_what_is_on_top_first() {
    let app = app();
    app.go(Screen::Models);
    app.drawer.set(true);
    let closed = RwSignal::new(false);
    app.dialogs.update(|d| {
        d.push(Callback::new(move |()| {
            closed.set(true);
            app.dialogs.update(|d| d.clear());
        }));
    });
    press_back();
    assert!(closed.get_untracked() && app.drawer.get_untracked());
    press_back();
    assert_eq!((app.drawer.get_untracked(), screen(app)), (false, Screen::Models));
    press_back();
    assert_eq!((screen(app), asked("app_hide").len()), (Screen::Chat, 0));
    press_back();
    assert_eq!((screen(app), asked("app_hide").len()), (Screen::Chat, 1));
}

#[test]
fn a_toast_goes_away_unless_a_newer_one_replaced_it() {
    let app = app();
    app.say("Copied");
    app.toast.set(Some("File saved".into()));
    let_time_pass();
    assert_eq!(app.toast.get_untracked().as_deref(), Some("File saved"));
    app.say("Copied");
    let_time_pass();
    assert_eq!(app.toast.get_untracked(), None);
}

#[test]
fn the_core_hears_when_the_app_is_in_view() {
    app();
    show(false);
    show(true);
    assert_eq!(asked("app_visible"), [json!({ "visible": false }), json!({ "visible": true })]);
}

// Chatting

#[test]
fn a_reply_is_streamed_and_then_replaced_by_the_saved_one() {
    let app = app();
    send(app);
    let args = json!({ "conversationId": null, "agentId": null, "skillId": null, "text": "Hi" });
    assert_eq!(asked("chat_send"), [args]);
    assert_eq!((app.open.get_untracked(), texts(app)), (Some("c1".into()), vec!["Hi".to_owned()]));

    token("m1", "Hel");
    token("m1", "lo");
    token("another", "!");
    assert_eq!(reply(app).text, "Hello");

    answer("messages_list", [message("u1", Role::User, "Hi"), message("m1", Role::Assistant, "Hello")]);
    done("another");
    assert_eq!(reply(app).text, "Hello");
    done("m1");
    assert_eq!((app.reply.get_untracked().is_none(), texts(app)), (true, vec!["Hi".into(), "Hello".into()]));
}

#[test]
fn text_that_comes_before_the_receipt_is_kept() {
    let app = app();
    answer_with("chat_send", |_| {
        token("m1", "Hello");
        Ok(json!({ "conversation_id": "c1", "message_id": "m1" }))
    });
    app.send("Hi".into());
    assert_eq!((reply(app).text.as_str(), reply(app).message_id.as_deref()), ("Hello", Some("m1")));
}

#[test]
fn opening_another_chat_leaves_the_reply_alone() {
    let app = app();
    send(app);
    answer("messages_list", [message("x", Role::User, "Older")]);
    app.open_conversation(Some("c0".into()));
    token("m1", "Hello");
    assert_eq!((reply(app).text.as_str(), reply(app).conversation_id.as_deref()), ("Hello", Some("c1")));
    done("m1");
    assert_eq!((app.reply.get_untracked().is_none(), texts(app)), (true, vec!["Older".to_owned()]));
}

#[test]
fn messages_of_a_chat_that_was_left_are_not_shown() {
    let app = app();
    answer_with("messages_list", move |args| {
        // The user is faster than the core.
        if args["conversationId"] == "slow" {
            app.open.set(Some("other".into()));
        }
        Ok(json!([message("x", Role::User, "From the slow chat")]))
    });
    app.open_conversation(Some("slow".into()));
    assert!(texts(app).is_empty());
}

#[test]
fn a_message_that_was_not_sent_goes_back_to_the_box() {
    let app = app();
    refuse("chat_send", broken());
    app.send("Hi".into());
    assert_eq!((app.draft.get_untracked().as_str(), error(app)), ("Hi", Some("It broke.".into())));
    assert!(texts(app).is_empty() && app.reply.get_untracked().is_none());

    // Unless the user already typed something else.
    app.draft.set("Next".into());
    app.send("Hi".into());
    assert_eq!(app.draft.get_untracked(), "Next");
}

#[test]
fn writing_again_asks_for_the_open_chat() {
    let app = app();
    send(app);
    done("m1");
    answer("chat_regenerate", SendReceipt { conversation_id: "c1".into(), message_id: "m2".into() });
    app.regenerate();
    assert_eq!(asked("chat_regenerate"), [json!({ "conversationId": "c1" })]);
    assert_eq!(reply(app).message_id.as_deref(), Some("m2"));
    app.stop();
    assert_eq!(asked("chat_stop").len(), 1);
}

#[test]
fn a_failed_reply_shows_why() {
    let app = app();
    send(app);
    emit(EVENT_CHAT_ERROR, ChatErrorEvent { message_id: "m1".into(), error: broken() });
    assert_eq!((app.reply.get_untracked().is_none(), error(app)), (true, Some("It broke.".into())));
}

fn ask_about_a_note(message_id: &str) {
    let tool =
        ToolUse { tool: "notes".into(), name: "Save".into(), input: "x".into(), result: None, failed: false };
    emit(EVENT_TOOL_CALL, ToolCallEvent { message_id: message_id.into(), tool });
    let event = ConfirmEvent {
        message_id: message_id.into(),
        call_id: "q1".into(),
        title: "Save this note?".into(),
        heading: String::new(),
        body: String::new(),
        yes: "Save".into(),
        no: "Don’t".into(),
    };
    emit(EVENT_CONFIRM, event);
}

#[test]
fn a_tool_asks_and_shows_its_result() {
    let app = app();
    send(app);
    ask_about_a_note("m1");
    assert_eq!(reply(app).question.unwrap().call_id, "q1");
    app.answer_question("older".into(), true);
    assert!(reply(app).question.is_some());
    app.answer_question("q1".into(), false);
    assert!(reply(app).question.is_none());
    assert_eq!(asked("tool_confirm")[1], json!({ "callId": "q1", "allow": false }));
    let result = "The user said no.".to_owned();
    emit(
        EVENT_TOOL_RESULT,
        ToolResultEvent { message_id: "m1".into(), result: result.clone(), failed: true },
    );
    let tool = &reply(app).tools[0];
    assert_eq!((&tool.result, tool.failed), (&Some(result), true));
}

#[test]
fn trying_out_a_skill_stays_out_of_the_chat() {
    let app = app();
    answer("skill_try", ());
    app.try_skill(SkillFields::default(), "Hi".into());
    token(TRYOUT, "Hello");
    ask_about_a_note(TRYOUT);
    done(TRYOUT);
    let tryout = app.tryout.get_untracked().unwrap();
    assert_eq!((tryout.text.as_str(), tryout.done, tryout.question.is_none()), ("Hello", true, true));
    assert!(app.reply.get_untracked().is_none());

    refuse("skill_try", broken());
    app.try_skill(SkillFields::default(), "Hi".into());
    assert_eq!((app.tryout.get_untracked().is_none(), error(app)), (true, Some("It broke.".into())));
}

#[test]
fn deleting_the_open_chat_starts_a_new_one() {
    let app = app();
    answer("conversation_delete", ());
    send(app);
    done("m1");
    app.delete_conversation("c0".into());
    assert_eq!(app.open.get_untracked().as_deref(), Some("c1"));
    app.delete_conversation("c1".into());
    assert_eq!((app.open.get_untracked(), texts(app).len()), (None, 0));
    assert_eq!(app.toast.get_untracked().as_deref(), Some("Chat deleted"));
}

// Agents and skills

#[test]
fn a_chat_opens_with_its_agent_or_skill() {
    let app = app();
    app.agents.set(vec![agent("cook", None)]);
    app.skills.set(vec![skill("sums", None)]);
    app.conversations.set(vec![chat("c1", Some("cook"), None), chat("c2", None, Some("sums"))]);
    app.open_conversation(Some("c1".into()));
    assert_eq!((app.open_agent().unwrap().id.as_str(), app.open_skill()), ("cook", None));
    app.open_conversation(Some("c2".into()));
    assert_eq!((app.open_agent(), app.open_skill().unwrap().id.as_str()), (None, "sums"));
    app.open_conversation(None);
    assert_eq!((app.open_agent(), app.open_skill()), (None, None));
}

#[test]
fn a_skill_is_saved_only_with_a_chat_that_exists() {
    let app = app();
    app.agent.set(Some("cook".into()));
    app.choose_skill(Some("sums".into()));
    assert_eq!((app.agent.get_untracked(), app.skill.get_untracked()), (None, Some("sums".into())));
    app.open.set(Some("c1".into()));
    answer("conversation_set_skill", ());
    app.choose_skill(None);
    assert_eq!(asked("conversation_set_skill"), [json!({ "conversationId": "c1", "skillId": null })]);
}

#[test]
fn the_wanted_model_answers_only_if_it_is_here() {
    let app = app();
    let answers = || app.answering_model().unwrap().id;
    app.agents.set(vec![agent("on b", Some("b")), agent("on c", Some("c")), agent("any", None)]);
    app.skills.set(vec![skill("on b", Some("b"))]);
    assert_eq!(answers(), "a");
    app.skill.set(Some("on b".into()));
    assert_eq!(answers(), "b");
    // An agent decides for its skills.
    app.agent.set(Some("any".into()));
    assert_eq!(answers(), "a");
    app.agent.set(Some("on b".into()));
    assert_eq!(answers(), "b");
    app.agent.set(Some("on c".into()));
    assert_eq!(answers(), "a");
}

#[test]
fn an_agent_whose_model_is_missing_asks_first() {
    let app = app();
    app.go(Screen::Agents);
    app.chat_with(agent("on c", Some("c")));
    assert_eq!((app.needs_model.get_untracked().unwrap().id.as_str(), screen(app)), ("on c", Screen::Agents));
    app.chat_with(agent("on b", Some("b")));
    assert_eq!((app.agent.get_untracked().as_deref(), screen(app)), (Some("on b"), Screen::Chat));

    let empty = app_with(&["a"], &[]);
    empty.chat_with(agent("any", None));
    assert!(empty.needs_model.get_untracked().is_some());
}

#[test]
fn the_editor_closes_once_the_agent_is_saved() {
    let app = app();
    app.go(Screen::Agents);
    app.edit(None);
    let editing = app.editing.get_untracked().unwrap();
    assert_eq!((editing.id, editing.fields.model_id.as_deref()), (None, Some("a")));

    refuse("agent_create", broken());
    spawn_local(app.save_agent(None, AgentFields::default()));
    assert_eq!((screen(app), error(app)), (Screen::AgentEditor, Some("It broke.".into())));
    answer("agent_create", "new");
    spawn_local(app.save_agent(None, AgentFields::default()));
    assert_eq!((screen(app), error(app)), (Screen::Agents, None));

    let cook = agent("cook", None);
    app.edit(Some(cook.clone()));
    answer("agent_update", ());
    spawn_local(app.save_agent(Some("cook".into()), cook.fields.clone()));
    assert_eq!(asked("agent_update"), [json!({ "agent": cook })]);
}

#[test]
fn deleting_what_the_open_chat_uses_lets_go_of_it() {
    let app = app();
    answer("agent_delete", ());
    answer("skill_delete", ());
    app.agent.set(Some("cook".into()));
    app.skill.set(Some("sums".into()));
    spawn_local(app.delete_agent("other".into()));
    app.delete_skill("other".into());
    assert!(app.agent.get_untracked().is_some() && app.skill.get_untracked().is_some());
    spawn_local(app.delete_agent("cook".into()));
    app.delete_skill("sums".into());
    assert!(app.agent.get_untracked().is_none() && app.skill.get_untracked().is_none());
}

#[test]
fn skills_are_saved_and_added_from_files() {
    let app = app();
    app.go(Screen::Skills);
    app.edit_skill(None, SkillFields::default());
    answer("skill_create", "new");
    spawn_local(app.save_skill(None, SkillFields::default()));
    assert_eq!(screen(app), Screen::Skills);

    answer("skill_import", ());
    app.import_skill();
    assert_eq!(app.toast.get_untracked(), None, "the user chose no file");
    answer("skill_import", "id");
    app.import_skill();
    assert_eq!(app.toast.get_untracked().as_deref(), Some("Skill added"));
}

// Models and downloads

#[test]
fn the_first_model_opens_the_chat() {
    let app = app_with(&["a"], &[]);
    answer("download_start", ());
    app.start_download("a".into());
    assert_eq!(screen(app), Screen::Download);
    emit(EVENT_DOWNLOAD, download("a", DownloadState::Downloading));
    emit(EVENT_DOWNLOAD, Download { bytes_done: 50, ..download("a", DownloadState::Downloading) });
    assert_eq!((app.download("a").unwrap().bytes_done, app.downloads.get_untracked().len()), (50, 1));

    catalog(&["a**"]);
    emit(EVENT_DOWNLOAD, download("a", DownloadState::Ready));
    assert_eq!((screen(app), app.arrived.get_untracked()), (Screen::Chat, None));
    assert!(app.downloads.get_untracked().is_empty());
}

#[test]
fn another_model_asks_before_it_is_used() {
    let app = app();
    app.show_download("c".into());
    emit(EVENT_DOWNLOAD, download("c", DownloadState::Verifying));
    catalog(&["a**", "b*", "c*"]);
    emit(EVENT_DOWNLOAD, download("c", DownloadState::Ready));
    assert_eq!((screen(app), app.arrived.get_untracked().as_deref()), (Screen::Models, Some("c")));

    // It doesn't take the user away from another screen.
    app.home();
    emit(EVENT_DOWNLOAD, download("b", DownloadState::Ready));
    assert_eq!((screen(app), app.arrived.get_untracked().as_deref()), (Screen::Chat, Some("b")));
}

#[test]
fn a_cancelled_download_disappears() {
    let app = app();
    answer("download_cancel", ());
    app.go(Screen::Models);
    app.show_download("c".into());
    emit(EVENT_DOWNLOAD, download("c", DownloadState::Paused));
    app.change_download("download_cancel");
    assert_eq!(asked("download_cancel"), [json!({ "modelId": "c" })]);
    emit(EVENT_DOWNLOAD, download("c", DownloadState::Cancelled));
    assert_eq!((screen(app), app.download("c")), (Screen::Models, None));
}

#[test]
fn a_download_that_cannot_start_says_why() {
    let app = app();
    refuse("download_start", broken());
    app.start_download("c".into());
    assert_eq!((screen(app), error(app)), (Screen::Chat, Some("It broke.".into())));
    refuse("hf_download", broken());
    spawn_local(app.download_found("x/y".into(), "y.gguf".into()));
    assert_eq!((screen(app), error(app)), (Screen::Chat, Some("It broke.".into())));
    answer("hf_download", "found");
    spawn_local(app.download_found("x/y".into(), "y.gguf".into()));
    assert_eq!((screen(app), app.fetching.get_untracked().as_str()), (Screen::Download, "found"));
}

#[test]
fn switching_shows_the_model_being_loaded() {
    let app = app();
    answer_with("model_set_active", move |_| {
        assert_eq!(app.switching.get_untracked().as_deref(), Some("b"));
        catalog(&["a*", "b**"]);
        Ok(Value::Null)
    });
    app.use_model("b".into());
    assert_eq!((app.switching.get_untracked(), app.active_model().unwrap().id.as_str()), (None, "b"));
}

#[test]
fn deleting_and_replacing_a_model() {
    let app = app();
    answer("model_delete", 1_100_000_000);
    app.delete_model("b".into());
    assert_eq!(app.toast.get_untracked().as_deref(), Some("Freed 1.1 GB"));
    answer("model_replace", ());
    app.replace_model();
    assert_eq!(asked("model_replace"), [json!({ "modelId": "a" })]);
    assert_eq!((screen(app), app.fetching.get_untracked().as_str()), (Screen::Download, "a"));
}

// Files, notes and settings

#[test]
fn a_file_is_only_saved_if_the_user_gave_it_a_name() {
    let app = app();
    answer("export", ());
    app.export(vec!["c1".into()], ExportFormat::Pdf);
    assert_eq!(asked("export"), [json!({ "conversationIds": ["c1"], "format": "pdf" })]);
    assert_eq!(app.toast.get_untracked(), None);
    answer("export", "chat.pdf");
    app.export(vec!["c1".into()], ExportFormat::Pdf);
    assert_eq!(app.toast.get_untracked().as_deref(), Some("File saved"));

    refuse("export", broken());
    app.export(vec!["c1".into(), "c2".into()], ExportFormat::Excel);
    assert_eq!(error(app).as_deref(), Some("It broke."));
    app.try_export_again();
    assert_eq!((app.exporting.get_untracked().unwrap().len(), error(app)), (2, None));
}

#[test]
fn a_deleted_note_leaves_the_list() {
    let app = app();
    let note = |id: &str| Note { id: id.into(), title: id.into(), body: String::new(), created_at: 0 };
    answer("notes_list", [note("a"), note("b")]);
    app.load_notes();
    refuse("note_delete", broken());
    app.delete_note("a".into());
    assert_eq!(app.notes.get_untracked().len(), 2);
    answer("note_delete", ());
    app.delete_note("a".into());
    assert_eq!(app.notes.get_untracked(), [note("b")]);
}

#[test]
fn settings_are_saved_once_the_user_pauses() {
    let app = app();
    answer("settings_set", ());
    for tokens in [512, 2048] {
        app.change_settings(|s| s.max_tokens = tokens);
    }
    assert_eq!(app.settings.get_untracked().unwrap().max_tokens, 2048);
    assert!(asked("settings_set").is_empty());
    let_time_pass();
    assert_eq!(asked("settings_set"), [json!({ "settings": Settings { max_tokens: 2048, ..settings() } })]);
}
