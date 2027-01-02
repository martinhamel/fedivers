mod actions;
mod common;
mod composer;
mod content;
mod css;
mod email;
mod helpers;
mod navigation;
mod storage;
mod thread;
mod time;
mod timeline;

use actions::*;
use common::*;
use composer::*;
use content::*;
use css::CSS;
use email::*;
use helpers::*;
use navigation::*;
use storage::*;
use thread::*;
use time::*;
use timeline::*;

#[component]
fn App() -> impl IntoView {
    let now_tick = RwSignal::new(js_sys::Date::now() as i64);
    NOW_TICK.with(|slot| *slot.borrow_mut() = Some(now_tick));
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let tick = Closure::<dyn FnMut()>::new(move || {
            now_tick.set(js_sys::Date::now() as i64);
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            30_000,
        );
        tick.forget();
    });
    let screen = RwSignal::new(Screen::Loading);
    let session = RwSignal::new(None::<Session>);
    let local_identities = RwSignal::new(Vec::<Session>::new());
    let (email_input, set_email_input) = signal(String::new());
    let (email_status, set_email_status) = signal(String::new());
    let (email_login_code, set_email_login_code) = signal(None::<String>);
    let (email_link_input, set_email_link_input) = signal(String::new());
    let (linked_emails, set_linked_emails) = signal(Vec::<Value>::new());
    let (linked_accounts, set_linked_accounts) = signal(Vec::<Value>::new());
    let (email_link_status, set_email_link_status) = signal(String::new());
    let (email_link_code, set_email_link_code) = signal(None::<String>);
    let (email_confirm_token, set_email_confirm_token) = signal(None::<(String, String)>);
    let (email_confirm_need_code, set_email_confirm_need_code) = signal(false);
    let (email_confirm_code, set_email_confirm_code) = signal(String::new());
    let (email_confirm_status, set_email_confirm_status) = signal(String::new());
    let (confirmation_window, set_confirmation_window) = signal(false);

    let (relay, set_relay) = signal(default_relay());
    let (username, set_username) = signal(String::new());
    let (content, set_content) = signal(String::new());
    let (composer_images, set_composer_images) = signal(Vec::<ComposerAttachment>::new());
    let (composer_images_pending, set_composer_images_pending) = signal(false);
    let (edit_id, set_edit_id) = signal(None::<String>);
    let (composer_preview_mode, set_composer_preview_mode) = signal(false);
    let (composer_preview, set_composer_preview) = signal(None::<Value>);
    let (composer_preview_url, set_composer_preview_url) = signal(None::<String>);
    let (composer_visibility, set_composer_visibility) = signal("public".to_string());
    let (composer_language, set_composer_language) = signal(preferred_language());
    let default_language = RwSignal::new(preferred_language());
    let (language_picker_open, set_language_picker_open) = signal(false);
    let (composer_suggest_kind, set_composer_suggest_kind) = signal(None::<String>);
    let (composer_suggest_items, set_composer_suggest_items) = signal(Vec::<Value>::new());
    let (composer_suggest_index, set_composer_suggest_index) = signal(0usize);
    let (composer_suggest_range, set_composer_suggest_range) = signal(None::<(u32, u32)>);
    let (composer_suggest_pos, set_composer_suggest_pos) = signal(None::<(f64, f64, f64)>);
    let composer_suggest_generation = RwSignal::new(0u32);
    let composer_suggest_timer = RwSignal::new(None::<i32>);
    let (reply_to, set_reply_to) = signal(None::<String>);
    let (reply_actor, set_reply_actor) = signal(None::<String>);
    let (reply_handle, set_reply_handle) = signal(None::<String>);
    let (quote_to, set_quote_to) = signal(None::<String>);
    let (quote_actor, set_quote_actor) = signal(None::<String>);
    let (quote_handle, set_quote_handle) = signal(None::<String>);
    let (status, set_status) = signal(String::new());
    Effect::new(move |_| {
        if status.get() == "__SESSION_EXPIRED__" {
            set_status.set(String::new());
            session.set(None);
            screen.set(Screen::Setup);
            spawn_local(async move {
                let _ = session_delete(None).await;
            });
            set_email_status.set(
                "Ta session a expiré. Reconnecte-toi avec ton adresse courriel ou DeltaChat."
                    .to_string(),
            );
        }
    });
    let (items, set_items) = signal(Vec::<Value>::new());
    let (lists, set_lists) = signal(Vec::<Value>::new());
    let (lists_open, set_lists_open) = signal(false);
    let (lists_status, set_lists_status) = signal(String::new());
    let (new_list_name, set_new_list_name) = signal(String::new());
    let (manage_list_id, set_manage_list_id) = signal(None::<i64>);
    let (list_add_query, set_list_add_query) = signal(String::new());
    let (list_add_results, set_list_add_results) = signal(Vec::<Value>::new());
    let (list_add_status, set_list_add_status) = signal(String::new());
    let selected_list = RwSignal::new(read_selected_list());
    TIMELINE_LIST.with(|slot| *slot.borrow_mut() = Some(selected_list));
    let (thread_open, set_thread_open) = signal(false);
    let (thread_over_profile, set_thread_over_profile) = signal(false);
    let (thread_items, set_thread_items) = signal(Vec::<Value>::new());
    let (thread_focus, set_thread_focus) = signal(None::<String>);
    let (thread_status, set_thread_status) = signal(String::new());
    let (thread_pushed, set_thread_pushed) = signal(false);
    let (composer_open, set_composer_open) = signal(false);
    Effect::new(move |_| {
        if !composer_open.get() {
            clear_composer_suggestions(
                composer_suggest_timer,
                composer_suggest_generation,
                set_composer_suggest_kind,
                set_composer_suggest_items,
                set_composer_suggest_index,
                set_composer_suggest_range,
            );
        }
    });
    // À l'ouverture du panneau d'édition (ou retour sur l'onglet Écrire),
    // place le focus dans le champ et le curseur en fin de texte.
    Effect::new(move |_| {
        if !composer_open.get() || composer_preview_mode.get() {
            return;
        }
        let callback = Closure::<dyn FnMut()>::new(move || {
            if let Some(textarea) = composer_textarea_element() {
                let end = textarea.value().encode_utf16().count() as u32;
                let _ = textarea.focus();
                let _ = textarea.set_selection_range(end, end);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                0,
            );
        }
        callback.forget();
    });
    let (search_open, set_search_open) = signal(false);
    let search_input_ref = NodeRef::<leptos::html::Input>::new();
    let (profile_open, set_profile_open) = signal(false);
    let (settings_open, set_settings_open) = signal(false);
    let (lightbox_images, set_lightbox_images) = signal(Vec::<(String, String)>::new());
    let (lightbox_index, set_lightbox_index) = signal(0usize);
    let (lightbox_zoom, set_lightbox_zoom) = signal(1.0_f64);
    let (lightbox_pan, set_lightbox_pan) = signal((0.0_f64, 0.0_f64));
    let (lightbox_drag, set_lightbox_drag) = signal(None::<(f64, f64, f64, f64)>);
    let lightbox_pointers = RwSignal::new(HashMap::<i32, (f64, f64)>::new());
    let lightbox_pinch = RwSignal::new(None::<(f64, f64)>);
    Effect::new(move |_| {
        let _ = lightbox_images.get();
        let _ = lightbox_index.get();
        set_lightbox_zoom.set(1.0);
        set_lightbox_pan.set((0.0, 0.0));
        set_lightbox_drag.set(None);
        lightbox_pointers.set(HashMap::new());
        lightbox_pinch.set(None);
    });
    let (view_open, set_view_open) = signal(false);
    let (view_actor, set_view_actor) = signal(None::<String>);
    let (view_data, set_view_data) = signal(None::<Value>);
    let (view_status, set_view_status) = signal(String::new());
    let (view_pushed, set_view_pushed) = signal(false);
    let (view_posts, set_view_posts) = signal(Vec::<Value>::new());
    let (view_posts_status, set_view_posts_status) = signal(String::new());
    let (view_following, set_view_following) = signal(Vec::<Value>::new());
    let (view_followers, set_view_followers) = signal(Vec::<Value>::new());
    let (view_relations_status, set_view_relations_status) = signal(String::new());
    let (relations_loaded, set_relations_loaded) = signal(None::<String>);
    let (hover_relation, set_hover_relation) = signal(None::<String>);
    let (view_tab, set_view_tab) = signal("posts".to_string());

    let open_reply_cb = Callback::new(
        move |(id, actor, visibility, language, mentioned): (
            String,
            String,
            String,
            Option<String>,
            Vec<String>,
        )| {
            set_edit_id.set(None);
            let handle = actor_address(&actor);
            let current_actor = session
                .get_untracked()
                .map(|stored| stored.actor)
                .unwrap_or_default();
            let mut handles = vec![handle.clone()];
            for mention in mentioned {
                if mention == actor || mention == current_actor {
                    continue;
                }
                let mention_handle = actor_address(&mention);
                if !handles.contains(&mention_handle) {
                    handles.push(mention_handle);
                }
            }
            let existing = content.get();
            let mut body = existing.trim_start().to_string();
            loop {
                let mut stripped = false;
                for mention in &handles {
                    if let Some(rest) = body.strip_prefix(mention.as_str()) {
                        if rest.is_empty()
                            || rest.chars().next().map(char::is_whitespace).unwrap_or(false)
                        {
                            body = rest.trim_start().to_string();
                            stripped = true;
                            break;
                        }
                    }
                }
                if !stripped {
                    break;
                }
            }
            let prefix = handles.join(" ");
            let text = if body.is_empty() {
                format!("{prefix} ")
            } else {
                format!("{prefix} {body}")
            };
            set_content.set(text);
            set_reply_to.set(Some(id));
            set_reply_actor.set(Some(actor));
            set_reply_handle.set(Some(handle));
            set_composer_preview_mode.set(false);
            set_composer_visibility.set(visibility);
            set_composer_language.set(
                language
                    .as_deref()
                    .and_then(supported_language)
                    .map(str::to_string)
                    .unwrap_or_else(preferred_language),
            );
            set_composer_open.set(true);
            set_search_open.set(false);
        },
    );

    let open_quote_cb = Callback::new(move |(id, actor): (String, String)| {
        set_edit_id.set(None);
        let handle = actor_address(&actor);
        set_quote_to.set(Some(id));
        set_quote_actor.set(Some(actor));
        set_quote_handle.set(Some(handle));
        set_reply_to.set(None);
        set_reply_actor.set(None);
        set_reply_handle.set(None);
        set_composer_preview_mode.set(false);
        set_composer_visibility.set("public".to_string());
        set_composer_language.set(preferred_language());
        set_composer_open.set(true);
        set_search_open.set(false);
    });

    Effect::new(move |_| {
        if !composer_preview_mode.get() {
            return;
        }
        let url = first_url(&content.get());
        if url == composer_preview_url.get() {
            return;
        }
        set_composer_preview_url.set(url.clone());
        set_composer_preview.set(None);
        let Some(url) = url else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        let url_for_check = url.clone();
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.preview(&url_for_check).await
            }
            .await;
            if composer_preview_url.get().as_deref() == Some(url_for_check.as_str()) {
                if let Ok(preview) = result {
                    if !preview.is_null() {
                        set_composer_preview.set(Some(preview));
                    }
                }
            }
        });
    });

    let open_edit_cb = Callback::new(
        move |(id, text, language): (String, String, Option<String>)| {
            set_edit_id.set(Some(id));
            set_reply_to.set(None);
            set_reply_actor.set(None);
            set_reply_handle.set(None);
            set_quote_to.set(None);
            set_quote_actor.set(None);
            set_quote_handle.set(None);
            set_content.set(text);
            set_composer_images.set(Vec::new());
            set_composer_images_pending.set(false);
            set_composer_preview_mode.set(false);
            set_composer_preview.set(None);
            set_composer_preview_url.set(None);
            set_composer_visibility.set("public".to_string());
            set_composer_language.set(
                language
                    .as_deref()
                    .and_then(supported_language)
                    .map(str::to_string)
                    .unwrap_or_else(preferred_language),
            );
            set_composer_open.set(true);
            set_search_open.set(false);
        },
    );
    provide_context(open_edit_cb);

    // Après chargement du fil, amène le message cliqué dans la vue.
    Effect::new(move |_| {
        if thread_open.get() && !thread_items.get().is_empty() {
            if let Some(document) = web_sys::window().and_then(|window| window.document()) {
                if let Some(element) = document.get_element_by_id("thread-focus") {
                    element.scroll_into_view();
                }
            }
        }
    });

    Effect::new(move |_| {
        if !view_open.get() {
            return;
        }
        let Some(actor) = view_actor.get() else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        set_view_posts.set(Vec::new());
        set_view_posts_status.set("Chargement des publications…".to_string());
        load_lists(
            session.get_untracked(),
            set_lists,
            set_lists_status,
            selected_list,
        );
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.profile_posts(&actor).await
            }
            .await;
            match result {
                Ok(items) => {
                    set_view_posts.set(items);
                    set_view_posts_status.set(String::new());
                }
                Err(error) => set_view_posts_status.set(format!("Erreur : {error}")),
            }
        });
    });
    Effect::new(move |_| {
        if !view_open.get() {
            return;
        }
        let tab = view_tab.get();
        let kind = if let Some(hover) = hover_relation.get() {
            Some(hover)
        } else if tab == "following" || tab == "followers" {
            Some(tab)
        } else {
            None
        };
        let Some(kind) = kind else {
            return;
        };
        let Some(actor) = view_actor.get() else {
            return;
        };
        let Some(stored) = session.get() else {
            return;
        };
        let key = format!("{kind}:{actor}");
        if relations_loaded.get().as_deref() == Some(key.as_str()) {
            return;
        }
        set_relations_loaded.set(Some(key));
        set_view_relations_status.set("Chargement…".to_string());
        spawn_local(async move {
            let result = async {
                let client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                if kind == "following" {
                    client.following(&actor).await
                } else {
                    client.followers(&actor).await
                }
            }
            .await;
            match result {
                Ok(items) => {
                    if kind == "following" {
                        set_view_following.set(items);
                    } else {
                        set_view_followers.set(items);
                    }
                    set_view_relations_status.set(String::new());
                }
                Err(error) => {
                    set_relations_loaded.set(None);
                    set_view_relations_status.set(format!("Erreur : {error}"));
                }
            }
        });
    });

    Effect::new(move |_| {
        let own_view = view_open.get()
            && view_actor
                .get()
                .map(|actor| {
                    session
                        .get()
                        .map(|stored| stored.actor == actor)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
        if !own_view && !settings_open.get() {
            return;
        }
        let Some(stored) = session.get() else {
            return;
        };
        spawn_local(async move {
            if let Ok(mut client) =
                Client::from_session(&stored.relay, &stored.actor, &stored.token)
            {
                if let Ok(items) = client.linked_emails().await {
                    set_linked_emails.set(items);
                }
                if let Ok(items) = client.linked_accounts().await {
                    set_linked_accounts.set(items);
                }
            }
        });
    });

    Effect::new(move |_| {
        if !search_open.get() {
            return;
        }
        if let Some(input) = search_input_ref.get() {
            let _ = input.focus();
        }
    });

    let (search_query, set_search_query) = signal(String::new());
    let (search_results, set_search_results) = signal(Vec::<Value>::new());
    let (search_statuses, set_search_statuses) = signal(Vec::<Value>::new());
    let (search_hashtags, set_search_hashtags) = signal(Vec::<Value>::new());
    let (search_status, set_search_status) = signal(String::new());
    let search_timer = RwSignal::new(None::<i32>);
    let (notifications, set_notifications) = signal(Vec::<Value>::new());
    let (notifications_unread, set_notifications_unread) = signal(0u64);
    let (notifications_open, set_notifications_open) = signal(false);

    // Empêche la page sous-jacente de défiler quand un overlay est ouvert.
    Effect::new(move |_| {
        let locked = thread_open.get()
            || view_open.get()
            || composer_open.get()
            || search_open.get()
            || notifications_open.get()
            || lists_open.get()
            || settings_open.get()
            || !lightbox_images.get().is_empty();
        if let Some(body) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.body())
        {
            let _ = body
                .style()
                .set_property("overflow", if locked { "hidden" } else { "" });
        }
    });

    Effect::new(move |_| {
        if screen.get() != Screen::Unlocked {
            set_notifications.set(Vec::new());
            set_notifications_unread.set(0);
            set_notifications_open.set(false);
            return;
        }
        set_notifications.set(Vec::new());
        load_notifications_count(session.get(), set_notifications_unread);
    });
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let poll = Closure::<dyn FnMut()>::new(move || {
            if screen.get_untracked() == Screen::Unlocked {
                if notifications_open.get_untracked() {
                    load_notifications(
                        session.get_untracked(),
                        set_notifications,
                        set_notifications_unread,
                    );
                } else {
                    load_notifications_count(session.get_untracked(), set_notifications_unread);
                }
            }
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            poll.as_ref().unchecked_ref(),
            15_000,
        );
        poll.forget();
    });
    Effect::new(move |_| {
        let current_screen = screen.get();
        let stored = session.get();
        if current_screen != Screen::Unlocked {
            set_lists.set(Vec::new());
            set_lists_open.set(false);
            set_manage_list_id.set(None);
            return;
        }
        load_lists(stored, set_lists, set_lists_status, selected_list);
    });
    let follow_states = RwSignal::new(HashMap::<String, bool>::new());
    let follow_pending = RwSignal::new(None::<String>);
    let (profile_name, set_profile_name) = signal(String::new());
    let (profile_summary_html, set_profile_summary_html) = signal(String::new());
    let (profile_summary_text, set_profile_summary_text) = signal(String::new());
    let (profile_avatar, set_profile_avatar) = signal(None::<String>);
    let (profile_header, set_profile_header) = signal(None::<String>);
    let (profile_status, set_profile_status) = signal(String::new());
    let (account_aliases, set_account_aliases) = signal(String::new());
    let (account_moved_to, set_account_moved_to) = signal(None::<String>);
    let (migration_target, set_migration_target) = signal(String::new());
    let (migration_status, set_migration_status) = signal(String::new());
    let (avatar_bytes, set_avatar_bytes) = signal(None::<Vec<u8>>);
    let (avatar_type, set_avatar_type) = signal(String::new());
    let (avatar_preview, set_avatar_preview) = signal(None::<String>);
    let (avatar_pending, set_avatar_pending) = signal(false);
    let (header_bytes, set_header_bytes) = signal(None::<Vec<u8>>);
    let (header_type, set_header_type) = signal(String::new());
    let (header_preview, set_header_preview) = signal(None::<String>);
    let (header_pending, set_header_pending) = signal(false);
    let (address_copy_status, set_address_copy_status) = signal(String::new());
    let (hover_account, set_hover_account) = signal(None::<String>);
    let (hover_profile, set_hover_profile) = signal(None::<Value>);
    let (hover_status, set_hover_status) = signal(String::new());
    let (hover_pos, set_hover_pos) = signal((0.0_f64, 0.0_f64));
    let hover_cache = Rc::new(RefCell::new(HashMap::<String, Value>::new()));
    let hover_hide_timer: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));

    let open_profile_cb = Callback::new(move |actor: String| {
        set_thread_over_profile.set(false);
        set_search_open.set(false);
        set_composer_open.set(false);
        set_notifications_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        set_hover_status.set(String::new());
        open_profile(
            session.get(),
            actor,
            true,
            set_view_open,
            set_view_actor,
            set_view_data,
            set_view_status,
            set_view_pushed,
        );
    });

    let open_thread_cb = Callback::new(move |id: String| {
        set_search_open.set(false);
        set_composer_open.set(false);
        set_notifications_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        set_hover_status.set(String::new());
        set_thread_over_profile.set(view_open.get());
        let initial = post_object_from_items(&items.get_untracked(), &id)
            .or_else(|| post_object_from_items(&thread_items.get_untracked(), &id))
            .or_else(|| post_object_from_items(&view_posts.get_untracked(), &id))
            .or_else(|| post_object_from_items(&search_statuses.get_untracked(), &id));
        load_thread(
            session.get(),
            id,
            true,
            initial,
            set_thread_open,
            set_thread_items,
            set_thread_focus,
            set_thread_status,
            set_thread_pushed,
        );
    });
    let (toast_message, set_toast_message) = signal(None::<String>);
    let toast_token = Arc::new(AtomicU32::new(0));
    let show_toast = Callback::new(move |message: String| {
        set_toast_message.set(Some(message));
        let token = toast_token.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let token_check = toast_token.clone();
        let callback = Closure::<dyn FnMut()>::new(move || {
            if token_check.load(Ordering::SeqCst) == token {
                set_toast_message.set(None);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                callback.as_ref().unchecked_ref(),
                4000,
            );
        }
        callback.forget();
    });
    provide_context(show_toast);

    Effect::new(move |_| {
        spawn_local(async move {
            if let Some(storage) = storage() {
                if storage.get_item(LEGACY_KEY).ok().flatten().is_some() {
                    let _ = storage.remove_item(LEGACY_KEY);
                }
            }
            match session_load().await {
                Ok(Some(found)) => {
                    let session_for_search = found.clone();
                    session.set(Some(found));
                    screen.set(Screen::Unlocked);
                    if let Some(tag) = hashtag_query() {
                        set_search_query.set(tag.clone());
                        set_search_open.set(true);
                        search_accounts(
                            Some(session_for_search),
                            tag,
                            set_search_results,
                            set_search_statuses,
                            set_search_hashtags,
                            set_search_status,
                        );
                        replace_app_url();
                    }
                }
                Ok(None) => {
                    screen.set(Screen::Setup);
                }
                Err(error) => {
                    set_status.set(format!("Stockage local indisponible : {error}"));
                    screen.set(Screen::Setup);
                }
            }

            let confirming_link = email_confirm_query().is_some();
            if !confirming_link {
                if let Some(storage) = storage() {
                    if let Some(raw) = storage.get_item("fedivers-email-pending").ok().flatten() {
                        if let Ok(pending) = serde_json::from_str::<Value>(&raw) {
                            let token = pending["token"].as_str().unwrap_or("").to_string();
                            let kind = pending["kind"].as_str().unwrap_or("login").to_string();
                            let browser = pending["browser"].as_str().map(str::to_string);
                            if !token.is_empty() {
                                start_email_confirmation_poll(
                                    token,
                                    kind,
                                    None,
                                    browser,
                                    session,
                                    screen,
                                    local_identities,
                                    set_email_confirm_token,
                                    set_email_confirm_need_code,
                                    set_email_confirm_status,
                                    Some(show_toast),
                                );
                            }
                        }
                    }
                }
            }
            if let Some((token, kind)) = email_confirm_query() {
                set_confirmation_window.set(true);
                let browser = storage().and_then(|storage| {
                    storage
                        .get_item(&format!("fedivers-email-browser-{token}"))
                        .ok()
                        .flatten()
                });
                confirm_and_apply_email(
                    token,
                    kind,
                    None,
                    browser,
                    true,
                    session,
                    screen,
                    local_identities,
                    set_email_confirm_token,
                    set_email_confirm_need_code,
                    set_email_confirm_status,
                    Some(show_toast),
                )
                .await;
            }
        });
    });

    Effect::new(move |_| {
        let stored = session.get();
        sync_state(
            stored.clone(),
            set_items,
            set_status,
            set_profile_name,
            set_profile_summary_html,
            set_profile_summary_text,
            set_profile_avatar,
            set_profile_header,
            set_profile_status,
        );
        if let (Some(stored), Some(actor)) = (stored.clone(), profile_query()) {
            open_profile(
                Some(stored),
                actor,
                false,
                set_view_open,
                set_view_actor,
                set_view_data,
                set_view_status,
                set_view_pushed,
            );
        } else if let (Some(stored), Some(id)) = (stored, thread_query()) {
            load_thread(
                Some(stored),
                id,
                false,
                None,
                set_thread_open,
                set_thread_items,
                set_thread_focus,
                set_thread_status,
                set_thread_pushed,
            );
        }
    });

    // Le bouton Retour du navigateur ferme le fil.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let popstate = Closure::<dyn FnMut()>::new(move || {
            if let Some(actor) = profile_query() {
                open_profile(
                    session.get(),
                    actor,
                    false,
                    set_view_open,
                    set_view_actor,
                    set_view_data,
                    set_view_status,
                    set_view_pushed,
                );
            } else {
                set_view_open.set(false);
                set_view_pushed.set(false);
            }
            match thread_query() {
                Some(id) => load_thread(
                    session.get(),
                    id,
                    false,
                    None,
                    set_thread_open,
                    set_thread_items,
                    set_thread_focus,
                    set_thread_status,
                    set_thread_pushed,
                ),
                None => {
                    set_thread_open.set(false);
                    set_thread_pushed.set(false);
                }
            }
        });
        let _ =
            window.add_event_listener_with_callback("popstate", popstate.as_ref().unchecked_ref());
        popstate.forget();
    });

    // Échap ferme le dialogue actif (le plus au-dessus d'abord).
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let keydown = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(
            move |ev: web_sys::KeyboardEvent| {
                if ev.key() != "Escape" {
                    return;
                }
                if !lightbox_images.get_untracked().is_empty() {
                    set_lightbox_images.set(Vec::new());
                    ev.prevent_default();
                    return;
                }
                if composer_open.get_untracked() {
                    set_composer_open.set(false);
                    set_reply_to.set(None);
                    set_reply_actor.set(None);
                    set_reply_handle.set(None);
                    set_quote_to.set(None);
                    set_quote_actor.set(None);
                    set_quote_handle.set(None);
                    set_edit_id.set(None);
                    ev.prevent_default();
                    return;
                }
                if search_open.get_untracked() {
                    set_search_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if notifications_open.get_untracked() {
                    set_notifications_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if lists_open.get_untracked() {
                    set_lists_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if settings_open.get_untracked() {
                    set_settings_open.set(false);
                    ev.prevent_default();
                    return;
                }
                if thread_open.get_untracked() {
                    close_thread(
                        set_thread_open,
                        set_thread_pushed,
                        thread_pushed.get_untracked(),
                    );
                    ev.prevent_default();
                    return;
                }
                if view_open.get_untracked() {
                    close_profile(
                        set_view_open,
                        set_view_pushed,
                        view_pushed.get_untracked(),
                    );
                    ev.prevent_default();
                }
            },
        );
        let _ =
            window.add_event_listener_with_callback("keydown", keydown.as_ref().unchecked_ref());
        keydown.forget();
    });

    // Carte de survol d'un compte : affiche un résumé et permet de s'abonner
    // ou de se désabonner sans quitter la page.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        // Pas de carte de survol sur les appareils tactiles sans survol.
        if !hover_supported() {
            return;
        }
        let Some(document) = window.document() else {
            return;
        };
        let cache_over = hover_cache.clone();
        let hide_timer = hover_hide_timer.clone();
        let over = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
            let Some(target) = ev
                .target()
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
            else {
                return;
            };
            if target
                .closest(".account-hover-card")
                .ok()
                .flatten()
                .is_some()
            {
                if let Some(handle) = hide_timer.take() {
                    if let Some(window) = web_sys::window() {
                        let _ = window.clear_timeout_with_handle(handle);
                    }
                }
                return;
            }
            let account = target
                .closest("[data-account]")
                .ok()
                .flatten()
                .and_then(|element| element.get_attribute("data-account"))
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    let anchor = target.closest("a[href]").ok().flatten()?;
                    let href = anchor.get_attribute("href")?;
                    ((href.starts_with("http://") || href.starts_with("https://"))
                        && is_actor_link(&href))
                    .then_some(href)
                });
            if let Some(handle) = hide_timer.take() {
                if let Some(window) = web_sys::window() {
                    let _ = window.clear_timeout_with_handle(handle);
                }
            }
            let Some(actor) = account else {
                let hide = Closure::<dyn FnMut()>::new(move || {
                    set_hover_account.set(None);
                    set_hover_profile.set(None);
                    set_hover_status.set(String::new());
                });
                if let Some(window) = web_sys::window() {
                    if let Ok(handle) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                        hide.as_ref().unchecked_ref(),
                        500,
                    ) {
                        hide_timer.set(Some(handle));
                    }
                }
                hide.forget();
                return;
            };
            if hover_account.get().as_deref() == Some(actor.as_str()) {
                return;
            }
            set_hover_account.set(Some(actor.clone()));
            let width = web_sys::window()
                .and_then(|window| window.inner_width().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(1024.0);
            let height = web_sys::window()
                .and_then(|window| window.inner_height().ok())
                .and_then(|value| value.as_f64())
                .unwrap_or(768.0);
            let x = (ev.client_x() as f64 + 12.0)
                .min((width - 340.0).max(8.0))
                .max(8.0);
            let y = (ev.client_y() as f64 + 16.0)
                .min((height - 290.0).max(8.0))
                .max(8.0);
            set_hover_pos.set((x, y));
            if let Some(cached) = cache_over.borrow().get(&actor).cloned() {
                set_hover_profile.set(Some(cached));
                set_hover_status.set(String::new());
                return;
            }
            set_hover_profile.set(None);
            set_hover_status.set("Chargement du profil…".to_string());
            let Some(stored) = session.get() else {
                return;
            };
            let actor_fetch = actor.clone();
            let cache_fetch = cache_over.clone();
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    client.profile(&actor_fetch).await
                }
                .await;
                match result {
                    Ok(profile) => {
                        cache_fetch
                            .borrow_mut()
                            .insert(actor_fetch.clone(), profile.clone());
                        if hover_account.get().as_deref() == Some(actor_fetch.as_str()) {
                            set_hover_profile.set(Some(profile));
                            set_hover_status.set(String::new());
                        }
                    }
                    Err(error) => {
                        if hover_account.get().as_deref() == Some(actor_fetch.as_str()) {
                            set_hover_status.set(format!("Profil indisponible : {error}"));
                        }
                    }
                }
            });
        });
        let _ = document
            .add_event_listener_with_callback("mouseover", over.as_ref().unchecked_ref());
        over.forget();

        let click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
            let inside = ev
                .target()
                .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                .and_then(|target| target.closest(".account-hover-card").ok().flatten())
                .is_some();
            if !inside {
                set_hover_account.set(None);
                set_hover_profile.set(None);
                set_hover_status.set(String::new());
            }
        });
        let _ = document.add_event_listener_with_callback("click", click.as_ref().unchecked_ref());
        click.forget();
    });

    // Le profil et le fil principal vivent sur le serveur : on les rafraîchit
    // quand on est en haut de l'écran (au retour sur l'onglet, au scroll vers le
    // haut et périodiquement). Quand on lit plus bas, on ne remplace pas le fil.
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };

        let focus = Closure::<dyn FnMut()>::new(move || {
            if page_at_top() {
                sync_state(
                    session.get(),
                    set_items,
                    set_status,
                    set_profile_name,
                    set_profile_summary_html,
                    set_profile_summary_text,
                    set_profile_avatar,
                    set_profile_header,
                    set_profile_status,
                );
            }
        });
        let _ = window.add_event_listener_with_callback("focus", focus.as_ref().unchecked_ref());
        focus.forget();

        if let Some(document) = window.document() {
            let visibility = Closure::<dyn FnMut()>::new(move || {
                if page_at_top() {
                    sync_state(
                        session.get(),
                        set_items,
                        set_status,
                        set_profile_name,
                        set_profile_summary_html,
                        set_profile_summary_text,
                        set_profile_avatar,
                        set_profile_header,
                        set_profile_status,
                    );
                }
            });
            let _ = document.add_event_listener_with_callback(
                "visibilitychange",
                visibility.as_ref().unchecked_ref(),
            );
            visibility.forget();
        }

        let last_scroll_refresh = Rc::new(Cell::new(0.0_f64));
        let last_scroll_refresh_scroll = last_scroll_refresh.clone();
        let scroll = Closure::<dyn FnMut()>::new(move || {
            if !page_at_top() {
                return;
            }
            let now = js_sys::Date::now();
            if now - last_scroll_refresh_scroll.get() < 4_000.0 {
                return;
            }
            last_scroll_refresh_scroll.set(now);
            sync_state(
                session.get(),
                set_items,
                set_status,
                set_profile_name,
                set_profile_summary_html,
                set_profile_summary_text,
                set_profile_avatar,
                set_profile_header,
                set_profile_status,
            );
        });
        let _ =
            window.add_event_listener_with_callback("scroll", scroll.as_ref().unchecked_ref());
        scroll.forget();

        let poll = Closure::<dyn FnMut()>::new(move || {
            if !page_at_top() {
                return;
            }
            last_scroll_refresh.set(js_sys::Date::now());
            sync_state(
                session.get(),
                set_items,
                set_status,
                set_profile_name,
                set_profile_summary_html,
                set_profile_summary_text,
                set_profile_avatar,
                set_profile_header,
                set_profile_status,
            );
        });
        let _ = window.set_interval_with_callback_and_timeout_and_arguments_0(
            poll.as_ref().unchecked_ref(),
            10_000,
        );
        poll.forget();
    });

    let on_create = move |_| {
        let relay = relay.get();
        let username = slugify(&username.get());
        if username.is_empty() {
            set_status.set("Choisis un nom d’utilisateur.".to_string());
            return;
        }
        set_status.set("Création…".to_string());
        spawn_local(async move {
            match Client::register_server(&relay, &username).await {
                Ok(client) => {
                    let stored = Session {
                        relay: client.relay().to_string(),
                        actor: client.actor().to_string(),
                        token: client.session_token(),
                    };
                    match session_save(&stored).await {
                        Ok(()) => set_status.set(String::new()),
                        Err(error) => set_status.set(format!("Session non enregistrée : {error}")),
                    }
                    session.set(Some(stored));
                    screen.set(Screen::Unlocked);
                }
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("409") {
                        set_status.set("Ce nom d’utilisateur existe déjà ; connecte-toi avec son adresse courriel ou DeltaChat.".to_string());
                    } else {
                        set_status.set(format!("Erreur : {message}"));
                    }
                }
            }
        });
    };

    let on_logout = move |_| {
        spawn_local(async move {
            let _ = session_delete(None).await;
            session.set(None);
            set_items.set(Vec::new());
            set_view_open.set(false);
            set_thread_open.set(false);
            set_profile_open.set(false);
            set_composer_open.set(false);
            set_search_open.set(false);
            set_lists_open.set(false);
            set_manage_list_id.set(None);
            set_lists.set(Vec::new());
            selected_list.set(None);
            persist_selected_list(None);
            set_hover_account.set(None);
            set_hover_profile.set(None);
            set_status.set(String::new());
            screen.set(Screen::Setup);
            replace_app_url();
            scroll_to_top();
        });
    };

    let on_confirm_email_code = move |_| {
        let Some((token, kind)) = email_confirm_token.get() else {
            return;
        };
        let code = email_confirm_code.get().trim().to_string();
        set_email_confirm_status.set("Vérification…".to_string());
        spawn_local(async move {
            confirm_and_apply_email(
                token,
                kind,
                Some(code),
                None,
                confirmation_window.get(),
                session,
                screen,
                local_identities,
                set_email_confirm_token,
                set_email_confirm_need_code,
                set_email_confirm_status,
                Some(show_toast),
            )
            .await;
        });
    };

    let confirm_email_cb = Callback::new(move |_: ()| on_confirm_email_code(()));

    let on_email_login = move |_| {
        let address = email_input.get().trim().to_string();
        if address.is_empty() {
            set_email_status
                .set("Indique ton adresse courriel ou DeltaChat (ou lien d’invitation).".to_string());
            return;
        }
        let relay = default_relay();
        set_email_login_code.set(None);
        set_email_status.set("Envoi du lien de confirmation…".to_string());
        spawn_local(async move {
            match Client::request_email_login(&relay, &address).await {
                Ok(value) => {
                    let token = value["token"].as_str().unwrap_or("").to_string();
                    let code = value["code"].as_str().unwrap_or("").to_string();
                    let browser = value["browser_token"].as_str().unwrap_or("").to_string();
                    if let Some(storage) = storage() {
                        let _ = storage.set_item(
                            &format!("fedivers-email-browser-{token}"),
                            &browser,
                        );
                    }
                    if let Some(storage) = storage() {
                        let pending = serde_json::json!({
                            "token": token,
                            "kind": "login",
                            "browser": browser,
                        });
                        let _ = storage.set_item("fedivers-email-pending", &pending.to_string());
                    }
                    set_email_login_code.set(Some(code.clone()));
                    set_email_status.set(
                        "Lien envoyé. Ouvre-le depuis ton courriel ou ton compte DeltaChat ; la confirmation sera reprise automatiquement ici. Sur un autre appareil, saisis le code indiqué dans le message."
                            .to_string(),
                    );
                    start_email_confirmation_poll(
                        token.clone(),
                        "login".to_string(),
                        Some(code.clone()),
                        Some(browser.clone()),
                        session,
                        screen,
                        local_identities,
                        set_email_confirm_token,
                        set_email_confirm_need_code,
                        set_email_confirm_status,
                        Some(show_toast),
                    );
                    set_email_confirm_token.set(Some((token, "login".to_string())));
                    set_email_confirm_need_code.set(true);
                    set_email_confirm_status.set(
                        "Saisis le code de confirmation indiqué dans le message, ou ouvre le lien de confirmation."
                            .to_string(),
                    );
                    scroll_to_top();
                }
                Err(error) => set_email_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_email_link = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let address = email_link_input.get().trim().to_string();
        if address.is_empty() {
            set_email_link_status
                .set("Indique ton adresse courriel ou DeltaChat (ou lien d’invitation).".to_string());
            return;
        }
        set_email_link_code.set(None);
        set_email_link_status.set("Envoi du lien de confirmation…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.request_email_link(&address).await
            }
            .await;
            match result {
                Ok(value) => {
                    let token = value["token"].as_str().unwrap_or("").to_string();
                    let code = value["code"].as_str().unwrap_or("").to_string();
                    let browser = value["browser_token"].as_str().unwrap_or("").to_string();
                    if let Some(storage) = storage() {
                        let _ = storage.set_item(
                            &format!("fedivers-email-browser-{token}"),
                            &browser,
                        );
                    }
                    if let Some(storage) = storage() {
                        let pending = serde_json::json!({
                            "token": token,
                            "kind": "link",
                            "browser": browser,
                        });
                        let _ = storage.set_item("fedivers-email-pending", &pending.to_string());
                    }
                    set_email_link_code.set(Some(code.clone()));
                    set_email_link_status.set(
                        "Lien envoyé. Ouvre-le depuis ton courriel ou ton compte DeltaChat ; la confirmation sera reprise automatiquement ici. Sur un autre appareil, saisis le code indiqué dans le message."
                            .to_string(),
                    );
                    start_email_confirmation_poll(
                        token.clone(),
                        "link".to_string(),
                        Some(code.clone()),
                        Some(browser.clone()),
                        session,
                        screen,
                        local_identities,
                        set_email_confirm_token,
                        set_email_confirm_need_code,
                        set_email_confirm_status,
                        Some(show_toast),
                    );
                    set_email_confirm_token.set(Some((token, "link".to_string())));
                    set_email_confirm_need_code.set(true);
                    set_email_confirm_status.set(
                        "Saisis le code de confirmation indiqué dans le message, ou ouvre le lien de confirmation."
                            .to_string(),
                    );
                }
                Err(error) => set_email_link_status.set(format!("Erreur : {error}")),
            }
        });
    };

    Effect::new(move |_| {
        if !profile_open.get() && !settings_open.get() {
            return;
        }
        let Some(stored) = session.get() else {
            return;
        };
        spawn_local(async move {
            let result = async {
                let client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.actor_json().await
            }
            .await;
            if let Ok(actor) = result {
                let aliases = actor
                    .get("alsoKnownAs")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                set_account_aliases.set(aliases);
                set_account_moved_to.set(
                    actor
                        .get("movedTo")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string),
                );
            }
        });
    });

    let on_save_aliases = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let aliases: Vec<String> = account_aliases
            .get()
            .split(|character: char| matches!(character, ',' | '\n' | ';'))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        set_migration_status.set("Enregistrement des alias…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.update_account_aliases(&aliases).await
            }
            .await;
            match result {
                Ok(value) => {
                    let saved = value["aliases"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    set_account_aliases.set(saved);
                    set_migration_status.set("Alias enregistrés.".to_string());
                }
                Err(error) => set_migration_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_move_account = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let target = migration_target.get().trim().to_string();
        if target.is_empty() {
            set_migration_status.set("Indique le compte cible.".to_string());
            return;
        }
        let confirmed = web_sys::window()
            .and_then(|window| {
                window
                    .confirm_with_message(
                        "Migrer ce compte ? L'activité Move sera envoyée à tous les abonnés.",
                    )
                    .ok()
            })
            .unwrap_or(false);
        if !confirmed {
            return;
        }
        set_migration_status.set("Migration en cours…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.move_account(&target).await
            }
            .await;
            match result {
                Ok(value) => {
                    set_account_moved_to.set(
                        value["movedTo"]
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .map(str::to_string),
                    );
                    set_migration_status.set(
                        "Migration effectuée : l'activité Move a été envoyée aux abonnés."
                            .to_string(),
                    );
                }
                Err(error) => set_migration_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_copy_address = move |_| {
        if let Some(stored) = session.get() {
            copy_text(actor_address(&stored.actor), set_address_copy_status);
        }
    };

    let on_save_profile = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        if avatar_pending.get() || header_pending.get() {
            set_profile_status.set("Lecture des images en cours…".to_string());
            return;
        }
        set_profile_status.set("Enregistrement…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                let avatar = match avatar_bytes.get() {
                    Some(bytes) => Some(client.upload_media(bytes, &avatar_type.get()).await?),
                    None => profile_avatar.get(),
                };
                let header = match header_bytes.get() {
                    Some(bytes) => Some(client.upload_media(bytes, &header_type.get()).await?),
                    None => profile_header.get(),
                };
                let summary = fedivers_core::markdown::to_html(&profile_summary_text.get());
                client
                    .update_profile(
                        &profile_name.get(),
                        &summary,
                        avatar.as_deref(),
                        header.as_deref(),
                    )
                    .await?;
                client.actor_json().await
            }
            .await;

            match result {
                Ok(profile) => {
                    let summary = profile
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    set_profile_name.set(
                        profile
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    );
                    set_profile_summary_text.set(html_to_text(&summary));
                    set_profile_summary_html.set(summary);
                    set_profile_avatar.set(actor_image(profile.get("icon")));
                    set_profile_header.set(actor_image(profile.get("image")));
                    set_avatar_bytes.set(None);
                    set_header_bytes.set(None);
                    set_avatar_preview.set(None);
                    set_header_preview.set(None);
                    set_avatar_pending.set(false);
                    set_header_pending.set(false);
                    set_profile_status.set("Profil mis à jour.".to_string());
                    refresh(Some(stored), set_items, set_status);
                }
                Err(error) => set_profile_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let on_post = move |_| {
        let Some(stored) = session.get() else {
            return;
        };
        let text = content.get();
        let text = text.trim().to_string();
        let visibility = composer_visibility.get();
        let language = composer_language.get();
        let images = composer_images.get();
        if text.is_empty() && images.is_empty() {
            return;
        }
        if edit_id.get().is_none() && visibility == "direct" && !text.contains('@') {
            set_status.set("Un message direct doit mentionner au moins un compte.".to_string());
            return;
        }
        if composer_images_pending.get() {
            set_status.set("Lecture des images en cours…".to_string());
            return;
        }
        let parent = reply_to.get();
        let parent_actor = reply_actor.get();
        let quote = quote_to.get();
        let quote_actor_value = quote_actor.get();
        let in_thread = thread_open.get();
        let thread_refresh_id = if in_thread { thread_focus.get() } else { None };
        let is_reply = parent.is_some();
        let editing = edit_id.get();
        set_status.set("Publication…".to_string());
        spawn_local(async move {
            match Client::from_session(&stored.relay, &stored.actor, &stored.token) {
                Ok(mut client) => {
                    let parent_focus = parent.clone();
                    let result = async {
                        let mut uploaded: Vec<(String, String, String)> = Vec::new();
                        for image in &images {
                            let url = client
                                .upload_media(image.bytes.clone(), &image.content_type)
                                .await?;
                            uploaded.push((url, image.content_type.clone(), image.alt.clone()));
                        }
                        let media: Vec<MediaRef> = uploaded
                            .iter()
                            .map(|(url, media_type, alt)| MediaRef {
                                url,
                                media_type,
                                alt,
                            })
                            .collect();
                        let language = Some(language.trim().to_string())
                            .filter(|language| !language.is_empty());
                        match (editing, quote, quote_actor_value, parent, parent_actor) {
                            (Some(object_id), _, _, _, _) => {
                                client
                                    .edit_with_attachments_language(
                                        &object_id,
                                        &text,
                                        &media,
                                        language.as_deref(),
                                    )
                                    .await
                            }
                            (_, Some(quote), Some(actor), _, _) => {
                                client
                                    .quote_with_attachments_visibility_language(
                                        &quote,
                                        &actor,
                                        &text,
                                        &media,
                                        &visibility,
                                        language.as_deref(),
                                    )
                                    .await
                            }
                            (_, _, _, Some(parent), Some(actor)) => {
                                client
                                    .reply_with_attachments_visibility_language(
                                        &text,
                                        &parent,
                                        &actor,
                                        &media,
                                        &visibility,
                                        language.as_deref(),
                                    )
                                    .await
                            }
                            _ => {
                                client
                                    .post_with_attachments_visibility_language(
                                        &text,
                                        &media,
                                        &visibility,
                                        language.as_deref(),
                                    )
                                    .await
                            }
                        }
                    }
                    .await;
                    match result {
                        Ok(_) => {
                            set_content.set(String::new());
                            set_composer_visibility.set("public".to_string());
                            set_composer_language.set(preferred_language());
                            set_composer_images.set(Vec::new());
                            set_composer_images_pending.set(false);
                            set_reply_to.set(None);
                            set_reply_actor.set(None);
                            set_reply_handle.set(None);
                            set_quote_to.set(None);
                            set_quote_actor.set(None);
                            set_quote_handle.set(None);
                            set_edit_id.set(None);
                            set_composer_preview_mode.set(false);
                            set_composer_preview.set(None);
                            set_composer_preview_url.set(None);
                            set_composer_open.set(false);
                            if view_open.get_untracked() {
                                if let Some(viewing) = view_actor.get_untracked() {
                                    let stored_for_view = stored.clone();
                                    spawn_local(async move {
                                        if let Ok(mut client) = Client::from_session(
                                            &stored_for_view.relay,
                                            &stored_for_view.actor,
                                            &stored_for_view.token,
                                        ) {
                                            if let Ok(items) = client.profile_posts(&viewing).await {
                                                set_view_posts.set(items);
                                            }
                                        }
                                    });
                                }
                            }
                            if in_thread {
                                let focus_id = thread_refresh_id
                                    .clone()
                                    .or(parent_focus);
                                if let Some(focus_id) = focus_id {
                                    refresh_thread_in_place(
                                        Some(stored),
                                        focus_id,
                                        set_thread_items,
                                    );
                                }
                            } else if !is_reply {
                                refresh(Some(stored), set_items, set_status);
                            }
                        }
                        Err(error) => set_status.set(format!("Erreur : {error}")),
                    }
                }
                Err(error) => set_status.set(format!("Erreur : {error}")),
            }
        });
    };

    let search_cb = Callback::new(move |_: ()| {
        let query = search_query.get().trim().to_string();
        search_accounts(
            session.get(),
            query,
            set_search_results,
            set_search_statuses,
            set_search_hashtags,
            set_search_status,
        );
    });
    let open_hashtag_cb = Callback::new(move |tag: String| {
        set_search_query.set(tag);
        set_search_open.set(true);
        set_composer_open.set(false);
        set_hover_account.set(None);
        set_hover_profile.set(None);
        search_cb.run(());
        scroll_to_top();
    });

    let select_list_cb = Callback::new(move |list: Option<i64>| {
        selected_list.set(list);
        persist_selected_list(list);
        set_lists_open.set(false);
        set_manage_list_id.set(None);
        let stored = session.get_untracked();
        refresh(stored.clone(), set_items, set_status);
        if let Some(stored) = stored {
            let selected = list;
            spawn_local(async move {
                sleep_ms(1200).await;
                if selected_list.get_untracked() == selected {
                    refresh(Some(stored), set_items, set_status);
                }
            });
        }
        scroll_to_top();
    });

    let create_list_cb = Callback::new(move |_: ()| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        let name = new_list_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_lists_status.set("Donne un nom à la liste.".to_string());
            return;
        }
        set_lists_status.set("Création…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.create_list(&name).await
            }
            .await;
            match result {
                Ok(_) => {
                    set_new_list_name.set(String::new());
                    set_lists_status.set("Liste créée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let rename_list_cb = Callback::new(move |(list_id, name): (i64, String)| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        set_lists_status.set("Renommage…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.rename_list(list_id, &name).await
            }
            .await;
            match result {
                Ok(_) => {
                    set_lists_status.set("Liste renommée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let delete_list_cb = Callback::new(move |list_id: i64| {
        let Some(stored) = session.get_untracked() else {
            return;
        };
        set_lists_status.set("Suppression…".to_string());
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                client.delete_list(list_id).await
            }
            .await;
            match result {
                Ok(_) => {
                    if selected_list.get_untracked() == Some(list_id) {
                        selected_list.set(None);
                        persist_selected_list(None);
                        refresh(Some(stored.clone()), set_items, set_status);
                    }
                    if manage_list_id.get_untracked() == Some(list_id) {
                        set_manage_list_id.set(None);
                    }
                    set_lists_status.set("Liste supprimée.".to_string());
                    load_lists(Some(stored), set_lists, set_lists_status, selected_list);
                }
                Err(error) => set_lists_status.set(format!("Erreur : {error}")),
            }
        });
    });

    let search_list_accounts_cb =
        Callback::new(move |(_list_id, query): (i64, String)| {
            let query = query.trim().to_string();
            if query.is_empty() {
                set_list_add_status.set(String::new());
                set_list_add_results.set(Vec::new());
                return;
            }
            let Some(stored) = session.get_untracked() else {
                return;
            };
            set_list_add_status.set("Recherche…".to_string());
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    client.search_known_accounts(&query).await
                }
                .await;
                if list_add_query.get_untracked().trim() != query {
                    return;
                }
                match result {
                    Ok(items) => {
                        set_list_add_status.set(if items.is_empty() {
                            "Aucun compte connu du serveur ne correspond.".to_string()
                        } else {
                            String::new()
                        });
                        set_list_add_results.set(items);
                    }
                    Err(error) => set_list_add_status.set(format!("Erreur : {error}")),
                }
            });
        });

    let set_list_member_cb =
        Callback::new(move |(list_id, actor, add): (i64, String, bool)| {
            let Some(stored) = session.get_untracked() else {
                return;
            };
            set_lists_status.set(
                if add {
                    "Ajout du compte…"
                } else {
                    "Retrait du compte…"
                }
                .to_string(),
            );
            spawn_local(async move {
                let result = async {
                    let mut client =
                        Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                    if add {
                        client.add_list_account(list_id, &actor).await
                    } else {
                        client.remove_list_account(list_id, &actor).await
                    }
                }
                .await;
                match result {
                    Ok(_) => {
                        let message = if add {
                            "Compte ajouté à la liste."
                        } else {
                            "Compte retiré de la liste."
                        };
                        set_lists_status.set(message.to_string());
                        set_view_status.set(message.to_string());
                        load_lists(
                            Some(stored.clone()),
                            set_lists,
                            set_lists_status,
                            selected_list,
                        );
                        if add {
                            let stored_delayed = stored.clone();
                            spawn_local(async move {
                                sleep_ms(1500).await;
                                if selected_list.get_untracked() == Some(list_id) {
                                    refresh(Some(stored_delayed), set_items, set_status);
                                }
                            });
                        } else if selected_list.get_untracked() == Some(list_id) {
                            refresh(Some(stored), set_items, set_status);
                        }
                    }
                    Err(error) => {
                        let message = format!("Erreur : {error}");
                        set_lists_status.set(message.clone());
                        set_view_status.set(message);
                    }
                }
            });
        });

    let close_composer_cb = Callback::new(move |_: ()| {
        set_composer_open.set(false);
        set_reply_to.set(None);
        set_reply_actor.set(None);
        set_reply_handle.set(None);
        set_quote_to.set(None);
        set_quote_actor.set(None);
        set_quote_handle.set(None);
        set_edit_id.set(None);
        set_composer_language.set(preferred_language());
        set_language_picker_open.set(false);
    });

    let loading = view! {
        <main class="app">
            <section class="card">
                <p class="muted">"Chargement…"</p>
            </section>
        </main>
    }
    .into_any();

    let setup = view! {
        <main class="app">
            <header class="top">
                <div>
                    <strong>"fedivers"</strong>
                </div>
            </header>
            {move || if email_confirm_token.get().is_some() {
                let is_login = email_confirm_token
                    .get()
                    .map(|(_, kind)| kind == "login")
                    .unwrap_or(false);
                view! {
                    <section class="card" id="email-confirm">
                        <h1>{if is_login { "Connexion" } else { "Confirmation" }}</h1>
                        {move || if email_confirm_need_code.get() {
                            view! {
                                <p class="hint">"Saisis le code à 6 chiffres reçu dans le message."</p>
                                <label>"Code de confirmation"
                                    <input
                                        inputmode="numeric"
                                        autocomplete="one-time-code"
                                        prop:value=move || email_confirm_code.get()
                                        on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                    />
                                </label>
                                <button class="primary" on:click=move |_| confirm_email_cb.run(())>
                                    "Valider"
                                </button>
                            }
                            .into_any()
                        } else {
                            view! { <p class="hint">"Validation en cours…"</p> }.into_any()
                        }}
                        <p class="status">{move || email_confirm_status.get()}</p>
                        <button on:click=move |_| {
                            set_email_confirm_token.set(None);
                            set_email_confirm_need_code.set(false);
                            set_email_confirm_code.set(String::new());
                            set_email_confirm_status.set(String::new());
                            set_email_status.set(String::new());
                            replace_app_url();
                        }>"Annuler"</button>
                    </section>
                }
                .into_any()
            } else {
                view! {
                    <section class="card">
                        <h1>"Créer un compte"</h1>
                        <p class="muted">
                            "Le compte est créé sur le serveur. Connecte ensuite ton adresse courriel ou DeltaChat pour t’y connecter depuis n’importe quel appareil."
                        </p>
                        <label>"Relais" <input
                            prop:value=move || relay.get()
                            on:input=move |ev| set_relay.set(event_target_value(&ev))
                        /></label>
                        <label>"Nom d’utilisateur" <input
                            placeholder="mon_compte"
                            prop:value=move || username.get()
                            on:input=move |ev| set_username.set(event_target_value(&ev))
                        /></label>
                        <p class="hint">"Identifiant : " {move || slugify(&username.get())}</p>
                        <button class="primary" on:click=on_create>"Créer mon compte"</button>
                        <p class="status">{move || status.get()}</p>
                    </section>
                    <section class="card">
                        <h1>"Se connecter avec courriel ou DeltaChat"</h1>
                        <p class="hint">
                            "Reçois un lien de confirmation par courriel (ou sur ton compte DeltaChat). Le lien ouvre une session sur le compte associé à cette adresse, sur cet appareil ou un autre."
                        </p>
                        <label>"Adresse courriel ou DeltaChat (ou lien d’invitation)"
                            <input
                                prop:value=move || email_input.get()
                                on:input=move |ev| set_email_input.set(event_target_value(&ev))
                            />
                        </label>
                        <button on:click=on_email_login>"Recevoir le lien de confirmation"</button>
                        <p class="status">{move || email_status.get()}</p>
                    </section>
                }
                .into_any()
            }}
        </main>
    }
    .into_any();

    let signed_in = view! {
        <main class="app">
            <header class="top">
                <div class="me">
                    <strong>"fedivers"</strong>
                    <span class="muted address">
                        {move || session.get().map(|s| actor_address(&s.actor)).unwrap_or_default()}
                    </span>
                </div>
                <div class="top-actions">
                    <button
                        class="logout-button top-preferences"
                        on:click=move |_| {
                            set_settings_open.update(|open| *open = !*open);
                            set_search_open.set(false);
                            set_composer_open.set(false);
                            set_notifications_open.set(false);
                            set_lists_open.set(false);
                        }
                    >
{ui_icon("gear")}
                        "Préférences"
                    </button>
                </div>
            </header>

            {move || email_confirm_token.get().map(|_| view! {
                <section class="card">
                    <h1>"Confirmation courriel / DeltaChat"</h1>
                    {move || if email_confirm_need_code.get() {
                        view! {
                            <label>"Code de confirmation"
                                <input
                                    prop:value=move || email_confirm_code.get()
                                    on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                />
                            </label>
                            <button class="primary btn-icon" on:click=move |_| confirm_email_cb.run(())>
                                {ui_icon("check")}"Valider le code"
                            </button>
                        }
                        .into_any()
                    } else {
                        view! {
                            <button
                                class="overlay-close"
                                title="Fermer"
                                aria-label="Fermer"
                                on:click=move |_| {
                                    set_email_confirm_token.set(None);
                                    replace_app_url();
                                }
                            >{close_icon()}</button>
                        }
                        .into_any()
                    }}
                    <p class="status">{move || email_confirm_status.get()}</p>
                </section>
            })}

            {move || composer_open.get().then(|| view! {
            <section class="card sheet composer-sheet" id="composer-sheet">
                <div class="sheet-head composer-head">
                    <h2 class="sheet-title">
                        {move || if edit_id.get().is_some() {
                            "Modifier le message"
                        } else if reply_to.get().is_some() {
                            "Répondre"
                        } else if quote_to.get().is_some() {
                            "Citer"
                        } else {
                            "Nouveau message"
                        }}
                    </h2>
                    <button
                        class="overlay-close"
                        title="Fermer"
                        aria-label="Fermer"
                        on:click=move |_| close_composer_cb.run(())
                    >{close_icon()}</button>
                </div>
                {move || reply_handle.get().map(|handle| view! {
                    <div class="reply-target">
                        <span>"En réponse à " <strong>{handle}</strong></span>
                    </div>
                })}
                {move || quote_handle.get().map(|handle| view! {
                    <div class="reply-target">
                        <span>"Citation de " <strong>{handle}</strong></span>
                    </div>
                })}
                <div class="composer-tabs">
                    <button
                        class:active=move || !composer_preview_mode.get()
                        on:click=move |_| set_composer_preview_mode.set(false)
                    >
                        {ui_icon("pencil")}"Écrire"
                    </button>
                    <button
                        class:active=move || composer_preview_mode.get()
                        on:click=move |_| set_composer_preview_mode.set(true)
                    >
                        {ui_icon("eye")}"Aperçu"
                    </button>
                </div>
                {move || if composer_preview_mode.get() {
                    let raw = content.get();
                    let html = display_html(&fedivers_core::markdown::to_html(&raw), None);
                    let empty = raw.trim().is_empty();
                    view! {
                        <div class="composer-preview">
                            {empty.then(|| view! {
                                <p class="muted">"Rien à prévisualiser pour l’instant."</p>
                            })}
                            <div class="post-content" inner_html=html></div>
                            {move || composer_preview.get().map(|preview| view! {
                                <LinkPreview preview=preview />
                            })}
                        </div>
                    }
                    .into_any()
                } else {
                    view! {
                        <textarea
                            id="composer-textarea"
                            aria-label=move || if edit_id.get().is_some() { "Modifier le message" } else { "Nouveau message" }
                            rows="9"
                            placeholder="Quoi de neuf ? Colle une image ou écris en **Markdown**… (@compte, #hashtag)"
                            prop:value=move || content.get()
                            on:input=move |ev| {
                                let text = event_target_value(&ev);
                                let textarea = ev
                                    .target()
                                    .and_then(|target| target.dyn_into::<web_sys::HtmlTextAreaElement>().ok());
                                let cursor = textarea
                                    .as_ref()
                                    .and_then(|target| target.selection_start().ok().flatten())
                                    .unwrap_or_else(|| text.encode_utf16().count() as u32);
                                set_composer_suggest_pos.set(
                                    textarea
                                        .as_ref()
                                        .and_then(composer_suggestion_position),
                                );
                                set_content.set(text.clone());
                                request_composer_suggestions(
                                    &text,
                                    cursor,
                                    session.get_untracked(),
                                    composer_suggest_timer,
                                    composer_suggest_generation,
                                    set_composer_suggest_kind,
                                    set_composer_suggest_items,
                                    set_composer_suggest_index,
                                    set_composer_suggest_range,
                                );
                            }
                            on:keydown=move |ev| {
                                let items = composer_suggest_items.get_untracked();
                                if items.is_empty() || composer_suggest_kind.get_untracked().is_none() {
                                    return;
                                }
                                let len = items.len();
                                match ev.key().as_str() {
                                    "ArrowDown" => {
                                        ev.prevent_default();
                                        set_composer_suggest_index.update(|index| {
                                            *index = (*index + 1) % len;
                                        });
                                    }
                                    "ArrowUp" => {
                                        ev.prevent_default();
                                        set_composer_suggest_index.update(|index| {
                                            *index = if *index == 0 { len - 1 } else { *index - 1 };
                                        });
                                    }
                                    "Enter" | "Tab" => {
                                        ev.prevent_default();
                                        let index = composer_suggest_index.get_untracked().min(len - 1);
                                        let Some(item) = items.get(index).cloned() else {
                                            return;
                                        };
                                        let sigil = composer_suggest_kind
                                            .get_untracked()
                                            .and_then(|kind| kind.chars().next())
                                            .unwrap_or('@');
                                        accept_composer_suggestion(
                                            content,
                                            set_content,
                                            composer_suggest_range.get_untracked(),
                                            sigil,
                                            &item,
                                            composer_suggest_timer,
                                            composer_suggest_generation,
                                            set_composer_suggest_kind,
                                            set_composer_suggest_items,
                                            set_composer_suggest_index,
                                            set_composer_suggest_range,
                                        );
                                    }
                                    "Escape" => {
                                        ev.prevent_default();
                                        ev.stop_propagation();
                                        clear_composer_suggestions(
                                            composer_suggest_timer,
                                            composer_suggest_generation,
                                            set_composer_suggest_kind,
                                            set_composer_suggest_items,
                                            set_composer_suggest_index,
                                            set_composer_suggest_range,
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            on:paste=move |ev| {
                                let files = clipboard_image_files(&ev);
                                if !files.is_empty() {
                                    ev.prevent_default();
                                    add_composer_images(
                                        files,
                                        set_composer_images,
                                        set_composer_images_pending,
                                        set_status,
                                    );
                                }
                            }
                        ></textarea>
                        <div class="composer-suggestions-anchor">
                    {move || {
                        let Some(kind) = composer_suggest_kind.get() else {
                            return ().into_any();
                        };
                        let items = composer_suggest_items.get();
                        if items.is_empty() {
                            return ().into_any();
                        }
                        let active_index = composer_suggest_index.get();
                        let sigil = kind.chars().next().unwrap_or('@');
                        let style = composer_suggest_pos
                            .get()
                            .map(|(left, top, width)| {
                                format!("left: {left}px; top: {top}px; width: {width}px;")
                            })
                            .unwrap_or_default();
                        view! {
                            <div class="composer-suggestions" role="listbox" style=style>
                                {items.into_iter().enumerate().map(|(index, item)| {
                                    let selected = index == active_index;
                                    let item_for_click = item.clone();
                                    let class = if selected {
                                        "composer-suggestion active"
                                    } else {
                                        "composer-suggestion"
                                    };
                                    if sigil == '@' {
                                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                                        let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                                        let name = item["name"]
                                            .as_str()
                                            .map(str::trim)
                                            .filter(|name| !name.is_empty())
                                            .map(str::to_string)
                                            .unwrap_or_else(|| handle.clone());
                                        let icon = item["icon"].as_str().map(str::to_string);
                                        let initial = handle
                                            .trim_start_matches('@')
                                            .chars()
                                            .next()
                                            .unwrap_or('?')
                                            .to_uppercase()
                                            .to_string();
                                        let avatar = match icon {
                                            Some(src) => view! {
                                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                            }
                                            .into_any(),
                                            None => view! {
                                                <span class="avatar avatar-fallback">{initial}</span>
                                            }
                                            .into_any(),
                                        };
                                        view! {
                                            <button
                                                type="button"
                                                class=class
                                                role="option"
                                                aria-selected=selected.to_string()
                                                on:mousedown=move |ev| ev.prevent_default()
                                                on:click=move |_| accept_composer_suggestion(
                                                    content,
                                                    set_content,
                                                    composer_suggest_range.get_untracked(),
                                                    '@',
                                                    &item_for_click,
                                                    composer_suggest_timer,
                                                    composer_suggest_generation,
                                                    set_composer_suggest_kind,
                                                    set_composer_suggest_items,
                                                    set_composer_suggest_index,
                                                    set_composer_suggest_range,
                                                    )
                                            >
                                                {avatar}
                                                <span class="who">
                                                    <span class="name">{name}</span>
                                                    <span class="handle">{handle}</span>
                                                </span>
                                            </button>
                                        }
                                        .into_any()
                                    } else {
                                        let tag = item["tag"]
                                            .as_str()
                                            .map(str::trim)
                                            .filter(|tag| !tag.is_empty())
                                            .map(|tag| format!("#{}", tag.trim_start_matches('#')))
                                            .unwrap_or_default();
                                        let count = item["count"].as_u64().unwrap_or(0);
                                        view! {
                                            <button
                                                type="button"
                                                class=class
                                                role="option"
                                                aria-selected=selected.to_string()
                                                on:mousedown=move |ev| ev.prevent_default()
                                                on:click=move |_| accept_composer_suggestion(
                                                    content,
                                                    set_content,
                                                    composer_suggest_range.get_untracked(),
                                                    '#',
                                                    &item_for_click,
                                                    composer_suggest_timer,
                                                    composer_suggest_generation,
                                                    set_composer_suggest_kind,
                                                    set_composer_suggest_items,
                                                    set_composer_suggest_index,
                                                    set_composer_suggest_range,
                                                    )
                                            >
                                                <span class="tag">{tag}</span>
                                                <span class="count">
                                                    {count} publication{if count > 1 { "s" } else { "" }}
                                                </span>
                                            </button>
                                        }
                                        .into_any()
                                    }
                                }).collect_view()}
                            </div>
                        }
                        .into_any()
                    }}
                        </div>
                    }
                    .into_any()
                }}
                <div class="composer-options">
                    {move || edit_id.get().is_none().then(|| view! {
                        <div class="composer-field">
                            <span class="composer-field-label">"Visibilité"</span>
                            <div class="composer-chips" role="group" aria-label="Visibilité">
                                <button
                                    type="button"
                                    class="composer-chip"
                                    class:active=move || composer_visibility.get() == "public"
                                    title="Public — tout le monde"
                                    on:click=move |_| {
                                        set_composer_visibility.set("public".to_string());
                                        set_language_picker_open.set(false);
                                    }
                                >"Public"</button>
                                <button
                                    type="button"
                                    class="composer-chip"
                                    class:active=move || composer_visibility.get() == "unlisted"
                                    title="Non listé — hors fils publics"
                                    on:click=move |_| {
                                        set_composer_visibility.set("unlisted".to_string());
                                        set_language_picker_open.set(false);
                                    }
                                >"Non listé"</button>
                                <button
                                    type="button"
                                    class="composer-chip"
                                    class:active=move || composer_visibility.get() == "followers"
                                    title="Abonnés — tes abonnés uniquement"
                                    on:click=move |_| {
                                        set_composer_visibility.set("followers".to_string());
                                        set_language_picker_open.set(false);
                                    }
                                >"Abonnés"</button>
                                <button
                                    type="button"
                                    class="composer-chip"
                                    class:active=move || composer_visibility.get() == "direct"
                                    title="Direct — comptes mentionnés uniquement"
                                    on:click=move |_| {
                                        set_composer_visibility.set("direct".to_string());
                                        set_language_picker_open.set(false);
                                    }
                                >"Direct"</button>
                            </div>
                        </div>
                    })}
                    <div class="composer-field composer-language-field">
                        <span class="composer-field-label">"Langue"</span>
                        <button
                            type="button"
                            class="composer-language-button"
                            class:open=move || language_picker_open.get()
                            aria-haspopup="true"
                            aria-expanded=move || language_picker_open.get().to_string()
                            on:click=move |_| set_language_picker_open.update(|open| *open = !*open)
                        >
                            <span>{move || language_label(&composer_language.get())}</span>
                            <span class="composer-language-code">{move || composer_language.get().to_uppercase()}</span>
                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                <path d="m6 9 6 6 6-6"></path>
                            </svg>
                        </button>
                    </div>
                </div>
                {move || language_picker_open.get().then(|| view! {
                    <div class="composer-language-panel" role="listbox" aria-label="Langue">
                        {LANGUAGES.iter().map(|(code, label)| {
                            let code = *code;
                            let active = move || composer_language.get() == code;
                            view! {
                                <button
                                    type="button"
                                    class="composer-language-chip"
                                    class:active=active
                                    role="option"
                                    aria-selected=move || active().to_string()
                                    on:click=move |_| {
                                        set_composer_language.set(code.to_string());
                                        persist_language(code);
                                        set_language_picker_open.set(false);
                                    }
                                >
                                    {format!("{label} ({code})")}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                })}
                {move || (!composer_images.get().is_empty()).then(|| view! {
                    <div class="composer-attachments">
                        {move || composer_images.get().into_iter().enumerate().map(|(index, image)| {
                            let preview = image.preview;
                            view! {
                                <div class="composer-attachment">
                                    <div class="composer-attachment-preview">
                                        <img src=preview alt="Aperçu de l’image jointe" />
                                        <button
                                            class="composer-remove"
                                            title="Retirer l’image"
                                            aria-label="Retirer l’image"
                                            on:click=move |_| {
                                                set_composer_images.update(|items| {
                                                    if index < items.len() {
                                                        items.remove(index);
                                                    }
                                                });
                                            }
                                        >
                                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                <path d="M18 6 6 18"></path>
                                                <path d="m6 6 12 12"></path>
                                            </svg>
                                        </button>
                                    </div>
                                    <label class="composer-alt">"Texte alternatif (alt)"
                                        <textarea
                                            rows="2"
                                            placeholder="Décris l’image pour l’accessibilité"
                                            prop:value=move || composer_images
                                                .get()
                                                .get(index)
                                                .map(|image| image.alt.clone())
                                                .unwrap_or_default()
                                            on:input=move |ev| {
                                                let value = event_target_value(&ev);
                                                set_composer_images.update(|items| {
                                                    if let Some(item) = items.get_mut(index) {
                                                        item.alt = value;
                                                    }
                                                });
                                            }
                                        ></textarea>
                                    </label>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                })}
                <div class="composer-footer">
                    <label class="composer-upload" title="Ajouter des images (ou colle-les dans le texte)" aria-label="Ajouter des images">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <rect x="3" y="3" width="18" height="18" rx="2"></rect>
                            <circle cx="8.5" cy="8.5" r="1.5"></circle>
                            <path d="m21 15-5-5L5 21"></path>
                        </svg>
                        "Images"
                        <input
                            type="file"
                            multiple=true
                            accept="image/png,image/jpeg,image/gif,image/webp"
                            on:change=move |ev| read_composer_images(
                                &ev,
                                set_composer_images,
                                set_composer_images_pending,
                                set_status,
                            )
                        />
                    </label>
                    <div class="composer-actions">
                        <button class="primary composer-submit btn-icon" on:click=on_post>
                            {move || if edit_id.get().is_some() { ui_icon("check") } else { ui_icon("send") }}
                            {move || if edit_id.get().is_some() { "Enregistrer" } else { "Publier" }}
                        </button>
                    </div>
                </div>
                <p class="status composer-status">{move || status.get()}</p>
            </section>
            })}

            {move || search_open.get().then(|| view! {
            <section class="card sheet" id="search-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Recherche"</h2>
                    <button
                        class="overlay-close"
                        title="Fermer"
                        aria-label="Fermer"
                        on:click=move |_| set_search_open.set(false)
                    >{close_icon()}</button>
                </div>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    if let Some(id) = search_timer.get_untracked() {
                        search_timer.set(None);
                        if let Some(window) = web_sys::window() {
                            let _ = window.clear_timeout_with_handle(id);
                        }
                    }
                    search_cb.run(());
                }>
                    <label>"Rechercher" <input
                        node_ref=search_input_ref
                        autofocus=true
                        placeholder="Compte, mot-clé ou #hashtag"
                        prop:value=move || search_query.get()
                        on:input=move |ev| {
                            set_search_query.set(event_target_value(&ev));
                            if let Some(id) = search_timer.get_untracked() {
                                search_timer.set(None);
                                if let Some(window) = web_sys::window() {
                                    let _ = window.clear_timeout_with_handle(id);
                                }
                            }
                            let callback = Closure::<dyn FnMut()>::new(move || {
                                search_timer.set(None);
                                search_cb.run(());
                            });
                            if let Some(window) = web_sys::window() {
                                if let Ok(id) = window
                                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                                        callback.as_ref().unchecked_ref(),
                                        300,
                                    )
                                {
                                    search_timer.set(Some(id));
                                }
                            }
                            callback.forget();
                        }
                    /></label>
                    <p class="hint">
                        "Recherche locale (comptes, messages et hashtags connus du serveur), mise à jour pendant la saisie."
                    </p>
                    <button type="submit" class="btn-icon">{ui_icon("search")}"Rechercher"</button>
                </form>
                <p class="status">{move || search_status.get()}</p>
                {move || (!search_results.get().is_empty()).then(|| view! {
                    <h2 class="search-section-title">"Comptes"</h2>
                })}
                <div class="search-results">
                    {move || search_results.get().into_iter().map(|item| {
                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                        let handle = item["handle"].as_str().unwrap_or(&actor).to_string();
                        let name = item["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| handle.clone());
                        let icon = item["icon"].as_str().map(str::to_string);
                        let initial = handle
                            .trim_start_matches('@')
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        let avatar = match icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let actor_for_who = actor.clone();
                        let actor_for_action = actor.clone();
                        let actor_for_state = actor.clone();
                        let actor_for_pending_btn = actor.clone();
                        let actor_for_pending_label = actor.clone();
                        let label = handle.clone();
                        let initially_following = item["following"].as_bool().unwrap_or(false);
                        let is_following = move || {
                            follow_states
                                .with(|states| states.get(&actor_for_state).copied())
                                .unwrap_or(initially_following)
                        };
                        view! {
                            <div class="search-result">
                                {avatar}
                                <div
                                    class="who"
                                    data-account=actor_for_who.clone()
                                    on:click=move |_| open_profile_cb.run(actor_for_who.clone())
                                >
                                    <span class="name">{name}</span>
                                    <span class="handle">{handle}</span>
                                </div>
                                <button
                                    disabled=move || {
                                        follow_pending.get().as_deref()
                                            == Some(actor_for_pending_btn.as_str())
                                    }
                                    on:click=move |_| {
                                        let following = follow_states
                                            .with(|states| states.get(&actor_for_action).copied())
                                            .unwrap_or(initially_following);
                                        toggle_follow_account(
                                            session.get(),
                                            actor_for_action.clone(),
                                            label.clone(),
                                            following,
                                            set_search_status,
                                            set_items,
                                            follow_states,
                                            follow_pending,
                                        );
                                    }
                                >
                                    {move || {
                                        if follow_pending.get().as_deref()
                                            == Some(actor_for_pending_label.as_str())
                                        {
                                            "…"
                                        } else if is_following() {
                                            "Se désabonner"
                                        } else {
                                            "Suivre"
                                        }
                                    }}
                                </button>
                            </div>
                        }
                    }).collect_view()}
                </div>
                <div class="search-hashtags">
                    {move || (!search_hashtags.get().is_empty()).then(|| view! {
                        <h2>"Hashtags"</h2>
                        <div class="hashtag-list">
                            {search_hashtags.get().into_iter().map(|item| {
                                let tag = item["tag"].as_str().unwrap_or("").to_string();
                                let count = item["count"].as_u64().unwrap_or(0);
                                let query = format!("#{tag}");
                                let query_for_click = query.clone();
                                view! {
                                    <button
                                        on:click=move |_| {
                                            set_search_query.set(query_for_click.clone());
                                            search_cb.run(());
                                        }
                                    >
                                        {query}" · "{count}
                                    </button>
                                }
                            }).collect_view()}
                        </div>
                    })}
                </div>
                {move || (!search_statuses.get().is_empty()).then(|| view! {
                    <div class="search-statuses">
                        <h2>"Messages"</h2>
                        {thread_items_view(
                            search_statuses.get(),
                            "",
                            open_profile_cb,
                            open_hashtag_cb,
                            open_thread_cb,
                            open_reply_cb,
                            open_quote_cb,
                            session,
                            set_items,
                            set_lightbox_images,
                            set_lightbox_index,
                            true,
                        )}
                    </div>
                })}
            </section>
            })}

            {move || notifications_open.get().then(|| view! {
            <section class="card sheet" id="notifications-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Notifications"</h2>
                    <button
                        class="overlay-close"
                        title="Fermer"
                        aria-label="Fermer"
                        on:click=move |_| set_notifications_open.set(false)
                    >{close_icon()}</button>
                </div>
                <div class="notifications-head">
                    <span class="muted">
                        {move || {
                            let count = notifications_unread.get();
                            if count == 0 {
                                "À jour".to_string()
                            } else {
                                format!("{count} non lue{}", if count > 1 { "s" } else { "" })
                            }
                        }}
                    </span>
                    {move || (!notifications.get().is_empty()).then(|| view! {
                        <button class="notif-read-all" on:click=move |_| {
                            let Some(stored) = session.get() else { return; };
                            set_notifications.update(|items| {
                                for item in items {
                                    item["read"] = Value::Bool(true);
                                }
                            });
                            spawn_local(async move {
                                if let Ok(mut client) = Client::from_session(
                                    &stored.relay,
                                    &stored.actor,
                                    &stored.token,
                                ) {
                                    if let Ok(result) = client.mark_notifications_read(None).await {
                                        if let Some(unread) = result["unread"].as_u64() {
                                            set_notifications_unread.set(unread);
                                        }
                                    }
                                }
                            });
                        }>"Tout marquer lu"</button>
                    })}
                </div>
                <div class="notifications-list">
                    {move || notifications.get().into_iter().map(|item| {
                        let id = item["id"].as_str().unwrap_or("").to_string();
                        let kind = item["kind"].as_str().unwrap_or("").to_string();
                        let actor = item["actor"].as_str().unwrap_or("").to_string();
                        let actor_name = item["actorName"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| actor.clone());
                        let actor_handle_text = item["actorHandle"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| actor_address(&actor));
                        let actor_icon = item["actorIcon"].as_str().map(str::to_string);
                        let object_id = item["objectId"].as_str().map(str::to_string);
                        let preview = item["preview"].as_str().unwrap_or("").to_string();
                        let created_at = item["createdAt"].as_str().unwrap_or("").to_string();
                        let read = item["read"].as_bool().unwrap_or(false);
                        let verb = match kind.as_str() {
                            "reply" => "a répondu à votre publication",
                            "mention" => "vous a mentionné",
                            "like" => "a aimé votre publication",
                            "boost" => "a partagé votre publication",
                            "follow" => "s’est abonné",
                            _ => "a interagi avec vous",
                        };
                        let initial = actor_handle_text
                            .trim_start_matches('@')
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        let avatar = match actor_icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let id_click = id.clone();
                        let id_update = id.clone();
                        let kind_click = kind.clone();
                        let actor_click = actor.clone();
                        let object_click = object_id.clone();
                        view! {
                            <button
                                class="notification-row"
                                class:unread=!read
                                on:click=move |_| {
                                    let id_inner = id_click.clone();
                                    let id_update_click = id_update.clone();
                                    if let Some(stored) = session.get() {
                                        spawn_local(async move {
                                            if let Ok(mut client) = Client::from_session(
                                                &stored.relay,
                                                &stored.actor,
                                                &stored.token,
                                            ) {
                                                if let Ok(result) = client
                                                    .mark_notifications_read(Some(&id_inner))
                                                    .await
                                                {
                                                    if let Some(unread) = result["unread"].as_u64() {
                                                        set_notifications_unread.set(unread);
                                                    }
                                                }
                                            }
                                        });
                                    }
                                    set_notifications.update(|items| {
                                        for item in items {
                                            if item["id"].as_str() == Some(id_update_click.as_str()) {
                                                item["read"] = Value::Bool(true);
                                            }
                                        }
                                    });
                                    set_notifications_open.set(false);
                                    if kind_click == "follow" {
                                        open_profile_cb.run(actor_click.clone());
                                    } else if let Some(object) = object_click.clone() {
                                        open_thread_cb.run(object);
                                    }
                                }
                            >
                                {avatar}
                                <span class="notification-body">
                                    <span class="notification-text">
                                        <strong>{actor_name}</strong>
                                        " "
                                        {verb}
                                    </span>
                                    <span class="handle">{actor_handle_text}</span>
                                    <span class="notification-preview">{preview}</span>
                                    <RelativeTime iso=created_at.to_string() />
                                </span>
                                {(!read).then(|| view! { <span class="notif-dot" aria-hidden="true"></span> })}
                            </button>
                        }
                    }).collect_view()}
                </div>
            </section>
            })}

            <div class="timeline-picker">
                <button
                    class:active=move || selected_list.get().is_none()
                    on:click=move |_| select_list_cb.run(None)
                >
                    "Accueil"
                </button>
                {move || lists.get().into_iter().map(|list| {
                    let id = list["id"].as_i64().unwrap_or(0);
                    let name = list["name"].as_str().unwrap_or("").to_string();
                    let count = list["count"].as_u64().unwrap_or(0);
                    view! {
                        <button
                            class:active=move || selected_list.get() == Some(id)
                            title=format!("{count} comptes")
                            on:click=move |_| select_list_cb.run(Some(id))
                        >
                            {name}
                        </button>
                    }
                }).collect_view()}
            </div>

            {move || lists_open.get().then(|| view! {
            <section class="card sheet" id="lists-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Listes thématiques"</h2>
                    <button
                        class="overlay-close"
                        title="Fermer"
                        aria-label="Fermer"
                        on:click=move |_| set_lists_open.set(false)
                    >{close_icon()}</button>
                </div>
                <p class="hint">
                    "Regroupe des comptes par thème et affiche leur fil dédié sans mélanger le reste."
                </p>
                <form class="list-create-form" on:submit=move |ev| {
                    ev.prevent_default();
                    create_list_cb.run(());
                }>
                    <label>"Nouvelle liste"
                        <input
                            placeholder="Vélos, Québec, Art…"
                            prop:value=move || new_list_name.get()
                            on:input=move |ev| set_new_list_name.set(event_target_value(&ev))
                        />
                    </label>
                    <button type="submit" class="btn-icon">{ui_icon("plus")}"Créer"</button>
                </form>
                <p class="status">{move || lists_status.get()}</p>
                <div class="lists-list">
                    {move || {
                        let all_lists = lists.get();
                        all_lists.into_iter().map(|list| {
                            let id = list["id"].as_i64().unwrap_or(0);
                            let name = list["name"].as_str().unwrap_or("").to_string();
                            let count = list["count"].as_u64().unwrap_or(0);
                            let accounts = list["accounts"].as_array().cloned().unwrap_or_default();
                            let name_rename = name.clone();
                            let name_delete = name.clone();
                            let is_managed_btn = move || manage_list_id.get() == Some(id);
                            let is_managed_panel = move || manage_list_id.get() == Some(id);
                            view! {
                                <div class="list-row" class:active=move || selected_list.get() == Some(id)>
                                    <div class="list-row-head">
                                        <div class="list-row-title">
                                            <strong>{name}</strong>
                                            <span class="muted">
                                                {format!("{count} compte{}", if count > 1 { "s" } else { "" })}
                                            </span>
                                        </div>
                                        <div class="list-row-actions">
                                            <button
                                                class="primary"
                                                on:click=move |_| select_list_cb.run(Some(id))
                                            >
                                                {move || if selected_list.get() == Some(id) { "Affiché" } else { "Afficher" }}
                                            </button>
                                            <button
                                                on:click=move |_| {
                                                    if manage_list_id.get_untracked() == Some(id) {
                                                        set_manage_list_id.set(None);
                                                    } else {
                                                        set_manage_list_id.set(Some(id));
                                                        set_list_add_query.set(String::new());
                                                        set_list_add_results.set(Vec::new());
                                                        set_list_add_status.set(String::new());
                                                    }
                                                }
                                            >
                                                {move || if is_managed_btn() { "Masquer" } else { "Gérer" }}
                                            </button>
                                        </div>
                                    </div>
                                    {move || is_managed_panel().then(|| view! {
                                        <div class="list-manage">
                                            <div class="list-manage-actions">
                                                <button on:click={
                                                    let current = name_rename.clone();
                                                    move |_| {
                                                        if let Some(window) = web_sys::window() {
                                                            if let Ok(Some(value)) = window.prompt_with_message_and_default("Renommer la liste", &current) {
                                                                let value = value.trim().to_string();
                                                                if !value.is_empty() && value != current {
                                                                    rename_list_cb.run((id, value));
                                                                }
                                                            }
                                                        }
                                                    }
                                                }>"Renommer"</button>
                                                <button on:click={
                                                    let current = name_delete.clone();
                                                    move |_| {
                                                        if let Some(window) = web_sys::window() {
                                                            if window
                                                                .confirm_with_message(&format!("Supprimer la liste « {current} » ?"))
                                                                .unwrap_or(false)
                                                            {
                                                                delete_list_cb.run(id);
                                                            }
                                                        }
                                                    }
                                                }>"Supprimer"</button>
                                            </div>
                                            <div class="list-accounts">
                                                {if accounts.is_empty() {
                                                    view! { <p class="hint">"Aucun compte dans cette liste."</p> }.into_any()
                                                } else {
                                                    accounts.clone().into_iter().map(|account| {
                                                        let actor = account["actor"].as_str().unwrap_or("").to_string();
                                                        let handle = account["handle"].as_str().unwrap_or("").to_string();
                                                        let label = account["name"]
                                                            .as_str()
                                                            .filter(|name| !name.trim().is_empty())
                                                            .map(str::to_string)
                                                            .unwrap_or_else(|| handle.clone());
                                                        let icon = account["icon"].as_str().map(str::to_string);
                                                        let initial = handle
                                                            .trim_start_matches('@')
                                                            .chars()
                                                            .next()
                                                            .unwrap_or('?')
                                                            .to_uppercase()
                                                            .to_string();
                                                        let avatar = match icon {
                                                            Some(src) => view! {
                                                                <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                            }
                                                            .into_any(),
                                                            None => view! {
                                                                <span class="avatar avatar-fallback small">{initial}</span>
                                                            }
                                                            .into_any(),
                                                        };
                                                        let actor_remove = actor.clone();
                                                        view! {
                                                            <div class="list-account">
                                                                {avatar}
                                                                <div class="who">
                                                                    <span class="name">{label}</span>
                                                                    <span class="handle">{handle}</span>
                                                                </div>
                                                                <button on:click=move |_| set_list_member_cb.run((id, actor_remove.clone(), false))>
                                                                    "Retirer"
                                                                </button>
                                                            </div>
                                                        }
                                                    }).collect_view().into_any()
                                                }}
                                            </div>
                                            <form class="list-add-form" on:submit=move |ev| {
                                                ev.prevent_default();
                                                search_list_accounts_cb.run((id, list_add_query.get_untracked()));
                                            }>
                                                <input
                                                    placeholder="Compte déjà connu du serveur (nom, @compte@domaine…)"
                                                    prop:value=move || list_add_query.get()
                                                    on:input=move |ev| {
                                                        let value = event_target_value(&ev);
                                                        set_list_add_query.set(value.clone());
                                                        search_list_accounts_cb.run((id, value));
                                                    }
                                                />
                                                <button type="submit">"Chercher"</button>
                                            </form>
                                            <p class="status">{move || list_add_status.get()}</p>
                                            <div class="list-add-results">
                                                {move || {
                                                    let list_id = id;
                                                    let current_lists = lists.get();
                                                    let members: HashSet<String> = current_lists
                                                        .iter()
                                                        .find(|item| item["id"].as_i64() == Some(list_id))
                                                        .and_then(|item| item["accounts"].as_array())
                                                        .map(|accounts| {
                                                            accounts
                                                                .iter()
                                                                .filter_map(|account| account["actor"].as_str().map(str::to_string))
                                                                .collect()
                                                        })
                                                        .unwrap_or_default();
                                                    list_add_results.get().into_iter().map(|account| {
                                                        let actor = account["actor"].as_str().unwrap_or("").to_string();
                                                        let handle = account["handle"].as_str().unwrap_or("").to_string();
                                                        let label = account["name"]
                                                            .as_str()
                                                            .filter(|name| !name.trim().is_empty())
                                                            .map(str::to_string)
                                                            .unwrap_or_else(|| handle.clone());
                                                        let icon = account["icon"].as_str().map(str::to_string);
                                                        let initial = handle
                                                            .trim_start_matches('@')
                                                            .chars()
                                                            .next()
                                                            .unwrap_or('?')
                                                            .to_uppercase()
                                                            .to_string();
                                                        let avatar = match icon {
                                                            Some(src) => view! {
                                                                <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                            }
                                                            .into_any(),
                                                            None => view! {
                                                                <span class="avatar avatar-fallback small">{initial}</span>
                                                            }
                                                            .into_any(),
                                                        };
                                                        let already = members.contains(&actor);
                                                        let actor_add = actor.clone();
                                                        view! {
                                                            <div class="list-account">
                                                                {avatar}
                                                                <div class="who">
                                                                    <span class="name">{label}</span>
                                                                    <span class="handle">{handle}</span>
                                                                </div>
                                                                <button
                                                                    disabled=already
                                                                    on:click=move |_| set_list_member_cb.run((list_id, actor_add.clone(), true))
                                                                >
                                                                    {if already { "Ajouté" } else { "Ajouter" }}
                                                                </button>
                                                            </div>
                                                        }
                                                    }).collect_view()
                                                }}
                                            </div>
                                        </div>
                                    })}
                                </div>
                            }
                        }).collect_view()
                    }}
                </div>
            </section>
            })}

            {move || settings_open.get().then(|| view! {
            <section class="card sheet" id="settings-sheet">
                <div class="sheet-head">
                    <h2 class="sheet-title">"Profil et préférences"</h2>
                    <button
                        class="overlay-close"
                        title="Fermer"
                        aria-label="Fermer"
                        on:click=move |_| set_settings_open.set(false)
                    >{close_icon()}</button>
                </div>
                <section class="settings-section">
                    <h3>"Profil"</h3>
                    <label>"Nom affiché"
                        <input
                            prop:value=move || profile_name.get()
                            on:input=move |ev| set_profile_name.set(event_target_value(&ev))
                        />
                    </label>
                    <label>"Description (Markdown)"
                        <textarea
                            rows="4"
                            prop:value=move || profile_summary_text.get()
                            on:input=move |ev| set_profile_summary_text.set(event_target_value(&ev))
                        ></textarea>
                    </label>
                    {move || {
                        let new_preview = avatar_preview.get();
                        let src = new_preview.clone().or_else(|| profile_avatar.get());
                        src.map(|src| view! {
                            <div class="settings-image-block">
                                <span class="settings-image-label">
                                    {if new_preview.is_some() { "Nouvel avatar" } else { "Avatar" }}
                                </span>
                                <img class="profile-preview" src=src alt="Avatar" />
                            </div>
                        })
                    }}
                    <div class="settings-upload-row">
                        <label class="composer-upload settings-upload">
                            {ui_icon("image")}
                            {move || if avatar_pending.get() {
                                "Lecture…"
                            } else if avatar_preview.get().is_some() {
                                "Changer l’avatar"
                            } else {
                                "Choisir un avatar"
                            }}
                            <input
                                type="file"
                                accept="image/png,image/jpeg,image/gif,image/webp"
                                on:change=move |ev| read_image(&ev, set_avatar_bytes, set_avatar_type, set_avatar_preview, set_avatar_pending, set_profile_status)
                            />
                        </label>
                    </div>
                    {move || {
                        let new_preview = header_preview.get();
                        let src = new_preview.clone().or_else(|| profile_header.get());
                        src.map(|src| view! {
                            <div class="settings-image-block">
                                <span class="settings-image-label">
                                    {if new_preview.is_some() { "Nouvelle image de fond" } else { "Image de fond" }}
                                </span>
                                <img class="profile-preview wide" src=src alt="Image de fond" />
                            </div>
                        })
                    }}
                    <div class="settings-upload-row">
                        <label class="composer-upload settings-upload">
                            {ui_icon("image")}
                            {move || if header_pending.get() {
                                "Lecture…"
                            } else if header_preview.get().is_some() {
                                "Changer l’image de fond"
                            } else {
                                "Choisir une image de fond"
                            }}
                            <input
                                type="file"
                                accept="image/png,image/jpeg,image/gif,image/webp"
                                on:change=move |ev| read_image(&ev, set_header_bytes, set_header_type, set_header_preview, set_header_pending, set_profile_status)
                            />
                        </label>
                    </div>
                    <button class="primary btn-icon" on:click=on_save_profile>{ui_icon("check")}"Enregistrer le profil"</button>
                    <p class="status">{move || profile_status.get()}</p>
                </section>
                <section class="settings-section">
                    <h3>"Langue par défaut"</h3>
                    <p class="hint">"Langue proposée par défaut pour les nouveaux messages."</p>
                    <div class="composer-language-panel settings-language-panel">
                        {LANGUAGES.iter().map(|(code, label)| {
                            let code = *code;
                            let active = move || default_language.get() == code;
                            view! {
                                <button
                                    type="button"
                                    class="composer-language-chip"
                                    class:active=active
                                    on:click=move |_| {
                                        default_language.set(code.to_string());
                                        persist_language(code);
                                        if !composer_open.get_untracked()
                                            && reply_to.get_untracked().is_none()
                                            && quote_to.get_untracked().is_none()
                                        {
                                            set_composer_language.set(code.to_string());
                                        }
                                    }
                                >
                                    {format!("{label} ({code})")}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </section>
                <section class="settings-section">
                    <h3>"Adresses liées"</h3>
                    {move || {
                        let items = linked_emails.get();
                        if items.is_empty() {
                            view! { <p class="hint">"Aucune adresse liée pour le moment."</p> }.into_any()
                        } else {
                            view! {
                                <ul class="linked-emails">
                                    {items.into_iter().enumerate().map(|(index, item)| {
                                        let email = item["email"].as_str().unwrap_or("").to_string();
                                        let delta_chat = item["deltaChat"].as_bool().unwrap_or(false);
                                        view! {
                                            <li class="linked-email-item" class:featured=index == 0>
                                                <span class="linked-email">
                                                    {delta_chat.then(|| view! {
                                                        <span class="linked-email-icon" title="Adresse DeltaChat">
                                                            {ui_icon("chat")}
                                                        </span>
                                                    })}
                                                    {email}
                                                </span>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                            }
                            .into_any()
                        }
                    }}
                    <p class="hint">
                        "Reçois un lien de confirmation par courriel ou sur ton compte DeltaChat pour lier une nouvelle adresse."
                    </p>
                    <label>"Ajouter une adresse courriel ou DeltaChat (ou lien d’invitation)"
                        <input
                            prop:value=move || email_link_input.get()
                            on:input=move |ev| set_email_link_input.set(event_target_value(&ev))
                        />
                    </label>
                    <button class="btn-icon" on:click=on_email_link>{ui_icon("mail")}"Envoyer le lien de confirmation"</button>
                    <p class="status">{move || email_link_status.get()}</p>
                    {move || (email_confirm_need_code.get()
                        && email_confirm_token.get().map(|(_, kind)| kind == "link").unwrap_or(false))
                        .then(|| view! {
                            <label>"Code de confirmation (dans le message)"
                                <input
                                    inputmode="numeric"
                                    autocomplete="one-time-code"
                                    prop:value=move || email_confirm_code.get()
                                    on:input=move |ev| set_email_confirm_code.set(event_target_value(&ev))
                                />
                            </label>
                            <button class="primary" on:click=move |_| confirm_email_cb.run(())>
                                "Valider le code"
                            </button>
                        })}
                </section>
                <section class="settings-section">
                    <h3>"Migration du compte"</h3>
                    <p class="hint">
                        "Pour migrer vers un compte compatible Mastodon : ajoute d'abord l'ancien compte dans les alias (alsoKnownAs) du nouveau compte, puis renseigne ce nouveau compte ici et lance la migration."
                    </p>
                    <label>"Alias alsoKnownAs (URLs ou @compte@domaine, séparés par des virgules)"
                        <textarea
                            rows="2"
                            prop:value=move || account_aliases.get()
                            on:input=move |ev| set_account_aliases.set(event_target_value(&ev))
                        ></textarea>
                    </label>
                    <button class="btn-icon" on:click=on_save_aliases>{ui_icon("link")}"Enregistrer les alias"</button>
                    {move || account_moved_to.get().map(|target| view! {
                        <p class="hint">"Compte migré vers " <strong>{target}</strong></p>
                    })}
                    <label>"Nouveau compte cible (URL ou @compte@domaine)"
                        <input
                            placeholder="@moi@mastodon.social"
                            prop:value=move || migration_target.get()
                            on:input=move |ev| set_migration_target.set(event_target_value(&ev))
                        />
                    </label>
                    <button class="danger btn-icon" on:click=on_move_account>{ui_icon("move")}"Migrer ce compte"</button>
                    <p class="status">{move || migration_status.get()}</p>
                </section>
                <section class="settings-section">
                    <h3>"Compte"</h3>
                    <div class="settings-account-row">
                        <span class="muted">
                            {move || session.get().map(|stored| actor_address(&stored.actor)).unwrap_or_default()}
                        </span>
                        <button class="btn-icon" on:click=on_copy_address>
                            {ui_icon("copy")}
                            {move || if address_copy_status.get() == "Copié" {
                                "Adresse copiée"
                            } else {
                                "Copier l’adresse"
                            }}
                        </button>
                    </div>
                    <button class="danger btn-icon" on:click=on_logout>{ui_icon("logout")}"Se déconnecter"</button>
                </section>
            </section>
            })}

            <section class="timeline" id="timeline">
                {move || {
                    items.get().into_iter().filter_map(|item| {
                        let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                        if kind == "Announce" {
                            let boosted = item.get("_object").cloned();
                            if !boosted.as_ref().map(Value::is_object).unwrap_or(false) {
                                return None;
                            }
                            let booster = item.get("actor").and_then(Value::as_str).unwrap_or("");
                            let booster_handle = actor_handle(booster);
                            let booster_initial = booster_handle
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string();
                            let booster_icon = item
                                .get("_actor")
                                .and_then(|actor| actor.get("icon"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let booster_name = actor_display_name(item.get("_actor"));
                            let booster_avatar = match booster_icon {
                                Some(src) => view! {
                                    <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                }
                                .into_any(),
                                None => view! {
                                    <span class="avatar avatar-fallback small">{booster_initial}</span>
                                }
                                .into_any(),
                            };
                            let published = item.get("published").and_then(Value::as_str).unwrap_or("");
                            let boosted_id = boosted
                                .as_ref()
                                .and_then(|object| object.get("id"))
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let class = if boosted_id.is_some() {
                                "post clickable boost"
                            } else {
                                "post boost"
                            };
                            let boosted_meta = boosted.clone();
                            let announce_id_for_boost = item.get("id").and_then(Value::as_str).map(str::to_string);
                            let boosted_by_me = item
                                .get("actor")
                                .and_then(Value::as_str)
                                .map(|actor| session.get().map(|stored| stored.actor == actor).unwrap_or(false))
                                .unwrap_or(false);
                            let boosted_view = boosted.map(|object| {
                                embedded_post(object, "Partagé", open_profile_cb, open_hashtag_cb, set_lightbox_images, set_lightbox_index).into_any()
                            });
                            return Some(view! {
                                <article
                                    class=class
                                    on:click=move |ev| {
                                        if link_from_event(&ev).is_some() {
                                            return;
                                        }
                                        if let Some(id) = boosted_id.clone() {
                                            open_thread_cb.run(id);
                                        }
                                    }
                                >
                                    <p class="boost-context">
                                        {booster_avatar}
                                        {match booster_name {
                                            Some(name) => view! {
                                                <strong class="author-name" data-account=booster.to_string()>{name}</strong>
                                            }
                                            .into_any(),
                                            None => view! {
                                                <strong data-account=booster.to_string()>{format!("@{booster_handle}")}</strong>
                                            }
                                            .into_any(),
                                        }}
                                        <span class="boost-label">
                                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                <path d="m17 1 4 4-4 4"></path>
                                                <path d="M3 11V9a4 4 0 0 1 4-4h14"></path>
                                                <path d="m7 23-4-4 4-4"></path>
                                                <path d="M21 13v2a4 4 0 0 1-4 4H3"></path>
                                            </svg>
                                            " a partagé"
                                        </span>
                                        <RelativeTime iso=published.to_string() />
                                    </p>
                                    {boosted_view}
                                    {boosted_meta.map(|object| view! {
                                        <PostMeta
                                            object=object
                                            session=session
                                            set_items=set_items
                                            open_profile=open_profile_cb
                                            open_thread=open_thread_cb
                                            open_reply=open_reply_cb
                                            open_quote=open_quote_cb
                                            reply_count=None
                                            initial_boost_id=if boosted_by_me { announce_id_for_boost.clone() } else { None }
                                            initially_boosted=boosted_by_me
                                        />
                                    })}
                                </article>
                            }
                            .into_any());
                        }
                        if kind != "Create" {
                            return None;
                        }
                        let object = item.get("object")?;
                        let raw = object.get("content").and_then(Value::as_str).unwrap_or("");
                        let content_html = display_html(raw, object.get("_mentions"));
                        let author = object
                            .get("attributedTo")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let handle = actor_handle(author);
                        let author_url = author.to_string();
                        let published = object.get("published").and_then(Value::as_str).unwrap_or("");
                        let images = post_images(&object);
                        let quote = object.get("_quote").cloned();
                        let post_id = object.get("id").and_then(Value::as_str).map(str::to_string);
                        let reply_to = object.get("inReplyTo").and_then(Value::as_str).map(str::to_string);
                        let clickable = post_id.is_some();
                        let icon = item
                            .get("_actor")
                            .and_then(|actor| actor.get("icon"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let display_name = actor_display_name(
                            item.get("_actor").or_else(|| object.get("_actor")),
                        );
                        let author_view = match display_name {
                            Some(name) => view! { <span class="author-name">{name}</span> }.into_any(),
                            None => view! { {format!("@{handle}")} }.into_any(),
                        };
                        let initial = handle.chars().next().unwrap_or('?').to_uppercase().to_string();
                        let avatar = match icon {
                            Some(src) => view! {
                                <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback">{initial}</span>
                            }
                            .into_any(),
                        };
                        let class = if clickable { "post clickable" } else { "post" };
                        let profile_for_author = open_profile_cb;
                        let profile_for_content = open_profile_cb;
                        let hashtag_for_content = open_hashtag_cb;
                        let author_for_click = author_url.clone();
                        Some(view! {
                            <article
                                class=class
                                on:click=move |ev| {
                                    if link_from_event(&ev).is_some() {
                                        return;
                                    }
                                    if let Some(id) = post_id.clone() {
                                        open_thread_cb.run(id);
                                    }
                                }
                            >
                                <header class="post-head">
                                    <div class="post-author">
                                        {avatar}
                                        <a
                                            class="author"
                                            href=author_url
                                            data-account=author_for_click.clone()
                                            on:click=move |ev| {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                profile_for_author.run(author_for_click.clone());
                                            }
                                        >
                                            {author_view}
                                        </a>
                                        {reply_to.clone().map(|_| view! {
                                            <span class="thread-badge" title="Dans une discussion">
                                                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                                                    stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                                    <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path>
                                                </svg>
                                                "fil"
                                            </span>
                                        })}
                                    </div>
                                    <div class="post-meta">
                                        <RelativeTime iso=published.to_string() />
                                    </div>
                                </header>
                                {match object.get("_thread_summary").and_then(Value::as_array).cloned() {
                                    Some(summary) if !summary.is_empty() => view! {
                                        <div class="thread-summary" on:click=|ev| ev.stop_propagation()>
                                            <span class="thread-summary-title">"Discussion"</span>
                                            <div class="thread-summary-list">
                                                {summary.into_iter().map(|entry| {
                                                    let id = entry["id"].as_str().unwrap_or("").to_string();
                                                    let actor = entry["actor"].as_str().unwrap_or("").to_string();
                                                    let name = entry["name"]
                                                        .as_str()
                                                        .map(str::trim)
                                                        .filter(|name| !name.is_empty())
                                                        .map(str::to_string)
                                                        .unwrap_or_else(|| actor_address(&actor));
                                                    let icon = entry["icon"].as_str().map(str::to_string);
                                                    let excerpt = entry["excerpt"].as_str().unwrap_or("").to_string();
                                                    let current = entry["current"].as_bool().unwrap_or(false);
                                                    let href = thread_server_href(&id);
                                                    let initial = name
                                                        .chars()
                                                        .next()
                                                        .unwrap_or('?')
                                                        .to_uppercase()
                                                        .to_string();
                                                    let avatar = match icon {
                                                        Some(src) => view! {
                                                            <img class="avatar small" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                                                        }
                                                        .into_any(),
                                                        None => view! {
                                                            <span class="avatar avatar-fallback small">{initial}</span>
                                                        }
                                                        .into_any(),
                                                    };
                                                    view! {
                                                        <a
                                                            class="thread-summary-item"
                                                            class:current=current
                                                            href=href
                                                            data-account=actor
                                                            on:click=|ev| ev.stop_propagation()
                                                        >
                                                            {avatar}
                                                            <span class="thread-summary-text">
                                                                <strong>{name}</strong>
                                                                <span class="thread-summary-excerpt">{excerpt}</span>
                                                            </span>
                                                        </a>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    }
                                    .into_any(),
                                    _ => reply_to.map(|_| view! {
                                        <p class="reply-context">"↳ Dans une discussion — clique pour voir le fil"</p>
                                    })
                                    .into_any(),
                                }}
                                <PostContent
                                    html=content_html
                                    open_profile=profile_for_content
                                    open_hashtag=hashtag_for_content
                                />
                                {quote.map(|quote| embedded_post(quote, "Citation", open_profile_cb, open_hashtag_cb, set_lightbox_images, set_lightbox_index))}
                                {object.get("_preview").filter(|preview| preview["url"].as_str().map(|url| !is_actor_link(url)).unwrap_or(true)).cloned().map(|preview| view! { <LinkPreview preview=preview compact=!images.is_empty() /> })}
                                {(!images.is_empty()).then(|| {
                                    let gallery = images.clone();
                                    view! {
                                    <div class="media-grid">
                                        {images.into_iter().enumerate().map(|(index, (image_url, alt))| {
                                            let href = image_url.clone();
                                            let gallery = gallery.clone();
                                            view! {
                                                <a
                                                    href=href
                                                    on:click=move |ev| {
                                                        ev.prevent_default();
                                                        ev.stop_propagation();
                                                        open_lightbox(gallery.clone(), index, set_lightbox_images, set_lightbox_index);
                                                    }
                                                >
                                                    <img src=image_url alt=alt loading="lazy" referrerpolicy="no-referrer" />
                                                </a>
                                            }
                                        }).collect_view()}
                                    </div>
                                    }
                                })}
                                <PostMeta
                                    object=object.clone()
                                    session=session
                                    set_items=set_items
                                    open_profile=open_profile_cb
                                    open_thread=open_thread_cb
                                    open_reply=open_reply_cb
                                    open_quote=open_quote_cb
                                    reply_count=None
                                    initial_boost_id=None
                                    initially_boosted=false
                                />
                            </article>
                        }
                        .into_any())
                    }).collect_view()
                }}
            </section>

            {move || thread_open.get().then(|| {
                let focus = thread_focus.get().unwrap_or_default();
                view! {
                    <div
                        class="thread-overlay"
                        class:above-profile=move || thread_over_profile.get()
                        on:click=move |_| close_thread(set_thread_open, set_thread_pushed, thread_pushed.get())
                    >
                        <section class="thread-panel" on:click=|ev| ev.stop_propagation()>
                            <header class="thread-head">
                                <h2>"Discussion"</h2>
                                <button
                                    class="overlay-close"
                                    title="Fermer"
                                    aria-label="Fermer"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        close_thread(set_thread_open, set_thread_pushed, thread_pushed.get());
                                    }
                                >{close_icon()}</button>
                            </header>
                            <p class="status">{move || thread_status.get()}</p>
                            {move || {
                                let items = thread_items.get();
                                thread_items_view(items, &focus, open_profile_cb, open_hashtag_cb, open_thread_cb, open_reply_cb, open_quote_cb, session, set_items, set_lightbox_images, set_lightbox_index, false)
                            }}
                        </section>
                    </div>
                }
            })}

            {move || view_open.get().then(|| {
                let data = view_data.get();
                view! {
                    <div
                        class="profile-overlay"
                        on:click=move |_| close_profile(set_view_open, set_view_pushed, view_pushed.get())
                    >
                        <section class="profile-card profile-view-card" on:click=|ev| ev.stop_propagation()>
                            <div class="profile-view-head">
                                <strong>"Profil"</strong>
                                <button
                                    class="overlay-close"
                                    title="Fermer"
                                    aria-label="Fermer"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        close_profile(set_view_open, set_view_pushed, view_pushed.get());
                                    }
                                >{close_icon()}</button>
                            </div>
                            {match data {
                                Some(profile) => {
                                    let actor = profile["actor"].as_str().unwrap_or("").to_string();
                                    let handle = profile["handle"].as_str().unwrap_or("").to_string();
                                    let name = profile["name"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|name| !name.is_empty())
                                        .map(str::to_string)
                                        .unwrap_or_else(|| handle.clone());
                                    let summary = profile["summary"].as_str().unwrap_or("").to_string();
                                    let icon = profile["icon"].as_str().map(str::to_string);
                                    let icon_for_zoom = icon.clone();
                                    let name_for_zoom = name.clone();
                                    let image = profile["image"].as_str().map(str::to_string);
                                    let initial = handle
                                        .trim_start_matches('@')
                                        .chars()
                                        .next()
                                        .unwrap_or('?')
                                        .to_uppercase()
                                        .to_string();
                                    let avatar = match icon {
                                        Some(src) => view! {
                                            <img class="avatar" src=src alt="" referrerpolicy="no-referrer" />
                                        }
                                        .into_any(),
                                        None => view! {
                                            <span class="avatar avatar-fallback">{initial}</span>
                                        }
                                        .into_any(),
                                    };
                                    let label = handle.clone();
                                    let handle_for_copy = handle.clone();
                                    let actor_for_state = actor.clone();
                                    let actor_for_pending_btn = actor.clone();
                                    let actor_for_pending_label = actor.clone();
                                    let follow_actor = actor.clone();
                                    let list_picker_actor = actor.clone();
                                    let profile_actor_for_shares = actor.clone();
                                    let initially_following = profile["following"].as_bool().unwrap_or(false);
                                    let is_following = move || {
                                        follow_states
                                            .with(|states| states.get(&actor_for_state).copied())
                                            .unwrap_or(initially_following)
                                    };
                                    let banner_class = if image.is_some() {
                                        "profile-banner"
                                    } else {
                                        "profile-banner placeholder"
                                    };
                                    let banner_style = image
                                        .as_ref()
                                        .map(|url| format!("background-image:url(\"{url}\")"))
                                        .unwrap_or_default();
                                    let posts_count = profile.pointer("/counts/posts").and_then(Value::as_u64).unwrap_or(0);
                                    let followers_count = profile.pointer("/counts/followers").and_then(Value::as_u64).unwrap_or(0);
                                    let following_count = profile.pointer("/counts/following").and_then(Value::as_u64).unwrap_or(0);
                                    let is_own = session
                                        .get()
                                        .map(|stored| stored.actor == actor)
                                        .unwrap_or(false);
                                    let tab = view_tab.get();
                                    let raw_posts = view_posts.get();
                                    let shares: Vec<Value> = raw_posts
                                        .iter()
                                        .filter(|item| item["type"].as_str() == Some("Announce"))
                                        .cloned()
                                        .collect();
                                    let mut notes: Vec<Value> = raw_posts
                                        .into_iter()
                                        .filter_map(|item| {
                                            let object = match item["type"].as_str() {
                                                Some("Create") => item.get("object").cloned(),
                                                _ => None,
                                            }?;
                                            if tab == "media" && post_images(&object).is_empty() {
                                                return None;
                                            }
                                            Some(object)
                                        })
                                        .collect();
                                    notes.sort_by(|left, right| {
                                        right["published"]
                                            .as_str()
                                            .unwrap_or("")
                                            .cmp(left["published"].as_str().unwrap_or(""))
                                    });
                                    let posts_status = view_posts_status.get();
                                    let shares_view = if shares.is_empty() {
                                        view! { <p class="status">"Aucun partage."</p> }.into_any()
                                    } else {
                                        view! {
                                            <div class="shares-list">
                                                {shares.into_iter().map(|item| {
                                                    let announce_id = item["id"].as_str().unwrap_or("").to_string();
                                                    let object = item.get("_object").cloned();
                                                    let target = object.as_ref().and_then(|o| o["id"].as_str()).unwrap_or("").to_string();
                                                    let author = object.as_ref().and_then(|o| o["attributedTo"].as_str()).unwrap_or("").to_string();
                                                    let published = item["published"].as_str().unwrap_or("").to_string();
                                                    let body = object.map(|object| embedded_post(
                                                        object,
                                                        "Partagé",
                                                        open_profile_cb,
                                                        open_hashtag_cb,
                                                        set_lightbox_images,
                                                        set_lightbox_index,
                                                    ).into_any()).unwrap_or_else(|| view! {
                                                        <p class="status">"Message partagé indisponible."</p>
                                                    }.into_any());
                                                    let can_unboost = is_own && !announce_id.is_empty() && !target.is_empty() && !author.is_empty();
                                                    let announce_for_click = announce_id.clone();
                                                    let target_for_click = target.clone();
                                                    let author_for_click = author.clone();
                                                    view! {
                                                        <article class="post share-item">
                                                            <p class="post-meta">
                                                                <span>"Partagé " <RelativeTime iso=published.to_string() /></span>
                                                            </p>
                                                            {body}
                                                            {can_unboost.then(|| view! {
                                                                <button on:click=move |_| {
                                                                    let Some(stored) = session.get() else { return; };
                                                                    let announce_id = announce_for_click.clone();
                                                                    let target = target_for_click.clone();
                                                                    let author = author_for_click.clone();
                                                                    set_view_status.set("Annulation du partage…".to_string());
                                                                    spawn_local(async move {
                                                                        let result = async {
                                                                            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                            client.unboost(&announce_id, &target, &author).await?;
                                                                            client.timeline_for_list(current_timeline_list()).await
                                                                        }.await;
                                                                        match result {
                                                                            Ok(items) => {
                                                                                set_items.set(items);
                                                                                set_view_posts.update(|posts| posts.retain(|post| post["id"].as_str() != Some(announce_id.as_str())));
                                                                                set_view_status.set("Partage annulé.".to_string());
                                                                            }
                                                                            Err(error) => set_view_status.set(format!("Erreur : {error}")),
                                                                        }
                                                                    });
                                                                }>"Annuler le partage"</button>
                                                            })}
                                                        </article>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }
                                        .into_any()
                                    };
                                    let posts_view = if tab == "following" {
                                        account_list_view(
                                            view_following.get(),
                                            view_relations_status.get(),
                                            open_profile_cb,
                                        )
                                    } else if tab == "followers" {
                                        account_list_view(
                                            view_followers.get(),
                                            view_relations_status.get(),
                                            open_profile_cb,
                                        )
                                    } else if tab == "shares" {
                                        shares_view
                                    } else if notes.is_empty() {
                                        view! {
                                            <p class="status">
                                                {if posts_status.is_empty() {
                                                    if tab == "media" { "Aucun média." } else { "Aucune publication." }
                                                } else {
                                                    posts_status.as_str()
                                                }}
                                            </p>
                                        }
                                        .into_any()
                                    } else {
                                        thread_items_view(
                                            notes,
                                            "",
                                            open_profile_cb,
                                            open_hashtag_cb,
                                            open_thread_cb,
                                            open_reply_cb,
                                            open_quote_cb,
                                            session,
                                            set_items,
                                            set_lightbox_images,
                                            set_lightbox_index,
                                            true,
                                        )
                                        .into_any()
                                    };
                                    view! {
                                        <div class=banner_class style=banner_style></div>
                                        <div class="profile-body">
                                            <div
                                                class="profile-avatar profile-avatar-zoom"
                                                on:click=move |_| {
                                                    if let Some(src) = icon_for_zoom.clone() {
                                                        open_lightbox(
                                                            vec![(src, format!("Photo de profil de {name_for_zoom}"))],
                                                            0,
                                                            set_lightbox_images,
                                                            set_lightbox_index,
                                                        );
                                                    }
                                                }
                                            >{avatar}</div>
                                            <div class="profile-meta">
                                                <h1>{name}</h1>
                                                <div class="profile-handle-row">
                                                    <span class="muted">{handle}</span>
                                                    <button
                                                        type="button"
                                                        class="copy-handle"
                                                        title=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                                                        aria-label=move || if address_copy_status.get() == "Copié" { "Adresse copiée" } else { "Copier l’adresse" }
                                                        on:click=move |_| copy_text(handle_for_copy.clone(), set_address_copy_status)
                                                    >
                                                        {move || if address_copy_status.get() == "Copié" {
                                                            ui_icon("check")
                                                        } else {
                                                            ui_icon("copy")
                                                        }}
                                                    </button>
                                                </div>
                                                <a
                                                    class="profile-original"
                                                    href=actor.clone()
                                                    target="_blank"
                                                    rel="noreferrer"
                                                >"Voir le profil original ↗"</a>
                                                <div
                                                    class="profile-bio"
                                                    inner_html=move || display_html(&summary, None)
                                                    on:click=move |ev| {
                                                        if let Some(href) = link_from_event(&ev) {
                                                            if let Some(tag) = hashtag_from_link(&href) {
                                                                if !is_local_hashtag_href(&href) {
                                                                    ev.prevent_default();
                                                                    ev.stop_propagation();
                                                                    open_hashtag_cb.run(tag);
                                                                }
                                                            }
                                                        }
                                                    }
                                                ></div>
                                            </div>
                                        </div>
                                        <div class="profile-stats">
                                            <button
                                                class="profile-stat"
                                                on:click=move |_| set_view_tab.set("posts".to_string())
                                            >
                                                <strong>{posts_count}</strong>" publications"
                                            </button>
                                            <span
                                                class="relation-stat"
                                                on:mouseenter=move |_| {
                                                    if hover_supported() {
                                                        set_hover_relation.set(Some("following".to_string()));
                                                    }
                                                }
                                                on:mouseleave=move |_| set_hover_relation.set(None)
                                            >
                                                <button
                                                    class="profile-stat"
                                                    on:click=move |_| set_view_tab.set("following".to_string())
                                                >
                                                    <strong>{following_count}</strong>" abonnements"
                                                </button>
                                                {move || {
                                                    (hover_relation.get().as_deref() == Some("following")).then(|| {
                                                        let items = view_following.get();
                                                        let status = view_relations_status.get();
                                                        view! {
                                                            <div
                                                                class="relation-popover"
                                                                on:click=|ev| ev.stop_propagation()
                                                            >
                                                                {account_list_view(items, status, open_profile_cb)}
                                                            </div>
                                                        }
                                                    })
                                                }}
                                            </span>
                                            <span
                                                class="relation-stat"
                                                on:mouseenter=move |_| {
                                                    if hover_supported() {
                                                        set_hover_relation.set(Some("followers".to_string()));
                                                    }
                                                }
                                                on:mouseleave=move |_| set_hover_relation.set(None)
                                            >
                                                <button
                                                    class="profile-stat"
                                                    on:click=move |_| set_view_tab.set("followers".to_string())
                                                >
                                                    <strong>{followers_count}</strong>" abonnés"
                                                </button>
                                                {move || {
                                                    (hover_relation.get().as_deref() == Some("followers")).then(|| {
                                                        let items = view_followers.get();
                                                        let status = view_relations_status.get();
                                                        view! {
                                                            <div
                                                                class="relation-popover"
                                                                on:click=|ev| ev.stop_propagation()
                                                            >
                                                                {account_list_view(items, status, open_profile_cb)}
                                                            </div>
                                                        }
                                                    })
                                                }}
                                            </span>
                                        </div>
                                        {is_own.then(|| view! {
                                            <div class="profile-accounts">
                                                <span class="section-label">"Comptes liés"</span>
                                                <div class="account-switch-list">
                                                    {move || linked_accounts.get().into_iter().map(|item| {
                                                        let target = item["actor"].as_str().unwrap_or("").to_string();
                                                        let name = item["name"].as_str().unwrap_or("").to_string();
                                                        let username = item["username"].as_str().unwrap_or("").to_string();
                                                        let is_current = session.get().map(|stored| stored.actor == target).unwrap_or(false);
                                                        let target_click = target.clone();
                                                        view! {
                                                            <button
                                                                class="account-switch"
                                                                class:current=is_current
                                                                disabled=is_current
                                                                on:click=move |_| {
                                                                    let Some(stored) = session.get() else { return; };
                                                                    let target = target_click.clone();
                                                                    if target == stored.actor { return; }
                                                                    spawn_local(async move {
                                                                        let result = async {
                                                                            let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                            client.switch_account(&target).await
                                                                        }.await;
                                                                        match result {
                                                                            Ok(value) => {
                                                                                let Some(token) = value["token"].as_str().map(str::to_string) else { return; };
                                                                                let actor = value["actor"].as_str().unwrap_or(&target).to_string();
                                                                                let new_session = Session {
                                                                                    relay: stored.relay.clone(),
                                                                                    actor,
                                                                                    token,
                                                                                };
                                                                                let _ = session_save(&new_session).await;
                                                                                session.set(Some(new_session.clone()));
                                                                                set_view_open.set(false);
                                                                                set_view_pushed.set(false);
                                                                                set_items.set(Vec::new());
                                                                                refresh(Some(new_session.clone()), set_items, set_status);
                                                                                load_profile(
                                                                                    Some(new_session),
                                                                                    set_profile_name,
                                                                                    set_profile_summary_html,
                                                                                    set_profile_summary_text,
                                                                                    set_profile_avatar,
                                                                                    set_profile_header,
                                                                                    set_profile_status,
                                                                                );
                                                                                scroll_to_top();
                                                                            }
                                                                            Err(error) => set_view_status.set(format!("Basculement impossible : {error}")),
                                                                        }
                                                                    });
                                                                }
                                                            >
                                                                <span class="account-switch-name">
                                                                    {if name.is_empty() { username.clone() } else { name }}
                                                                </span>
                                                                <span class="account-switch-handle">
                                                                    {format!("@{username}@fedivers.veloinfo.quebec")}
                                                                </span>
                                                                {is_current.then(|| view! { <span class="account-switch-badge">"actif"</span> })}
                                                            </button>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            </div>
                                        })}
                                        <div class="profile-actions">
                                            {if is_own {
                                                view! {
                                                    <button class="btn-icon" on:click=move |_| {
                                                        set_view_open.set(false);
                                                        set_view_pushed.set(false);
                                                        set_settings_open.set(true);
                                                        replace_app_url();
                                                        scroll_to_top();
                                                    }>{ui_icon("gear")}"Préférences"</button>
                                                }
                                                .into_any()
                                            } else {
                                                view! {
                                                    <button
                                                        disabled=move || {
                                                            follow_pending.get().as_deref()
                                                                == Some(actor_for_pending_btn.as_str())
                                                        }
                                                        on:click=move |_| {
                                                            let following = follow_states
                                                                .with(|states| states.get(&follow_actor).copied())
                                                                .unwrap_or(initially_following);
                                                            toggle_follow_account(
                                                                session.get(),
                                                                follow_actor.clone(),
                                                                label.clone(),
                                                                following,
                                                                set_view_status,
                                                                set_items,
                                                                follow_states,
                                                                follow_pending,
                                                            );
                                                        }
                                                    >
                                                        {move || {
                                                            if follow_pending.get().as_deref()
                                                                == Some(actor_for_pending_label.as_str())
                                                            {
                                                                "…"
                                                            } else if is_following() {
                                                                "Se désabonner"
                                                            } else {
                                                                "Suivre"
                                                            }
                                                        }}
                                                    </button>
                                                }
                                                .into_any()
                                            }}
                                            <p class="status">{move || view_status.get()}</p>
                                        </div>
                                        <section class="list-picker" aria-label="Ajouter à une liste">
                                            <div class="list-picker-title">"Ajouter à une liste"</div>
                                            {move || {
                                                let actor_id = list_picker_actor.clone();
                                                let lists_now = lists.get();
                                                if lists_now.is_empty() {
                                                    return view! {
                                                        <div class="list-picker-empty">
                                                            <p class="hint">"Aucune liste pour le moment."</p>
                                                            <button on:click=move |_| {
                                                                set_lists_open.set(true);
                                                                set_manage_list_id.set(None);
                                                                load_lists(
                                                                    session.get_untracked(),
                                                                    set_lists,
                                                                    set_lists_status,
                                                                    selected_list,
                                                                );
                                                            }>"Créer une liste"</button>
                                                        </div>
                                                    }
                                                    .into_any();
                                                }
                                                view! {
                                                    <div class="list-picker-list">
                                                        {lists_now.into_iter().map(|list| {
                                                            let list_id = list["id"].as_i64().unwrap_or(0);
                                                            let name = list["name"].as_str().unwrap_or("").to_string();
                                                            let member = list["accounts"]
                                                                .as_array()
                                                                .map(|accounts| {
                                                                    accounts.iter().any(|account| {
                                                                        account["actor"].as_str() == Some(actor_id.as_str())
                                                                    })
                                                                })
                                                                .unwrap_or(false);
                                                            let actor_click = actor_id.clone();
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class:selected=member
                                                                    aria-pressed=member.to_string()
                                                                    title=if member { "Retirer de cette liste" } else { "Ajouter à cette liste" }
                                                                    on:click=move |_| set_list_member_cb.run((list_id, actor_click.clone(), !member))
                                                                >
                                                                    {if member { "✓ " } else { "+ " }}{name}
                                                                </button>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                }
                                                .into_any()
                                            }}
                                        </section>
                                        <div class="profile-tabs">
                                            <button
                                                class:active=move || view_tab.get() == "posts"
                                                on:click=move |_| set_view_tab.set("posts".to_string())
                                            >
                                                "Publications"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "media"
                                                on:click=move |_| set_view_tab.set("media".to_string())
                                            >
                                                "Médias"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "shares"
                                                on:click={
                                                    let viewed_actor = profile_actor_for_shares.clone();
                                                    move |_| {
                                                        set_view_tab.set("shares".to_string());
                                                        if let Some(stored) = session.get() {
                                                            let viewed_actor = viewed_actor.clone();
                                                            spawn_local(async move {
                                                                let result = async {
                                                                    let mut client = Client::from_session(&stored.relay, &stored.actor, &stored.token)?;
                                                                    client.profile_posts(&viewed_actor).await
                                                                }.await;
                                                                if let Ok(items) = result {
                                                                    set_view_posts.set(items);
                                                                }
                                                            });
                                                        }
                                                    }
                                                }
                                            >
                                                "Partages"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "following"
                                                on:click=move |_| set_view_tab.set("following".to_string())
                                            >
                                                "Abonnements"
                                            </button>
                                            <button
                                                class:active=move || view_tab.get() == "followers"
                                                on:click=move |_| set_view_tab.set("followers".to_string())
                                            >
                                                "Abonnés"
                                            </button>
                                        </div>
                                        <div class="profile-posts">{posts_view}</div>
                                    }
                                    .into_any()
                                }
                                None => view! {
                                    <p class="status" style="padding:1.2rem">{move || view_status.get()}</p>
                                }
                                .into_any(),
                            }}
                        </section>
                    </div>
                }
            })}

            {move || {
                let images = lightbox_images.get();
                if images.is_empty() {
                    return None;
                }
                let index = lightbox_index.get().min(images.len() - 1);
                let total = images.len();
                let (url, alt) = images[index].clone();
                let caption = if alt.is_empty() { "Image".to_string() } else { alt.clone() };
                let prev_total = total;
                let next_total = total;
                Some(view! {
                    <div
                        class="lightbox"
                        on:click=move |_| set_lightbox_images.set(Vec::new())
                        on:wheel=move |ev: web_sys::WheelEvent| {
                            ev.prevent_default();
                            ev.stop_propagation();
                            let delta = ev.delta_y();
                            if delta == 0.0 {
                                return;
                            }
                            let factor = if delta < 0.0 { 1.12 } else { 0.89 };
                            let next = (lightbox_zoom.get_untracked() * factor).clamp(1.0, 5.0);
                            set_lightbox_zoom.set(next);
                            if next <= 1.001 {
                                set_lightbox_pan.set((0.0, 0.0));
                            }
                        }
                    >
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav prev"
                                    aria-label="Image précédente"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        lightbox_pointers.set(HashMap::new());
                                        set_lightbox_index.update(|index| {
                                            *index = if *index == 0 { prev_total - 1 } else { *index - 1 };
                                        });
                                    }
                                >
                                    "‹"
                                </button>
                            })
                        } else {
                            None
                        }}
                        <figure>
                            <div
                                class="lightbox-stage"
                                class:zoomed=move || (lightbox_zoom.get() > 1.001)
                                on:click=move |_| set_lightbox_images.set(Vec::new())
                                on:pointerdown=move |ev: web_sys::PointerEvent| {
                                    if ev.pointer_type() == "mouse" && ev.button() != 0 {
                                        return;
                                    }
                                    let id = ev.pointer_id();
                                    let x = ev.client_x() as f64;
                                    let y = ev.client_y() as f64;
                                    lightbox_pointers.update(|map| {
                                        map.insert(id, (x, y));
                                    });
                                    let count = lightbox_pointers.with_untracked(|map| map.len());
                                    if count >= 2 {
                                        let values: Vec<(f64, f64)> = lightbox_pointers
                                            .with_untracked(|map| map.values().copied().collect());
                                        let dx = values[0].0 - values[1].0;
                                        let dy = values[0].1 - values[1].1;
                                        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
                                        if lightbox_pinch.with_untracked(|pinch| pinch.is_none()) {
                                            lightbox_pinch.set(Some((
                                                distance,
                                                lightbox_zoom.get_untracked(),
                                            )));
                                        }
                                        set_lightbox_drag.set(None);
                                    } else if lightbox_zoom.get_untracked() > 1.001 {
                                        let (px, py) = lightbox_pan.get_untracked();
                                        set_lightbox_drag.set(Some((x, y, px, py)));
                                    }
                                }
                                on:pointermove=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    if !lightbox_pointers
                                        .with_untracked(|map| map.contains_key(&id))
                                    {
                                        return;
                                    }
                                    let x = ev.client_x() as f64;
                                    let y = ev.client_y() as f64;
                                    lightbox_pointers.update(|map| {
                                        map.insert(id, (x, y));
                                    });
                                    let count = lightbox_pointers.with_untracked(|map| map.len());
                                    if count >= 2 {
                                        let values: Vec<(f64, f64)> = lightbox_pointers
                                            .with_untracked(|map| map.values().copied().collect());
                                        let dx = values[0].0 - values[1].0;
                                        let dy = values[0].1 - values[1].1;
                                        let distance = (dx * dx + dy * dy).sqrt().max(1.0);
                                        if let Some((start_distance, start_zoom)) =
                                            lightbox_pinch.get_untracked()
                                        {
                                            let next = (start_zoom * distance / start_distance)
                                                .clamp(1.0, 5.0);
                                            set_lightbox_zoom.set(next);
                                            if next <= 1.001 {
                                                set_lightbox_pan.set((0.0, 0.0));
                                            }
                                        }
                                    } else if let Some((sx, sy, px, py)) =
                                        lightbox_drag.get_untracked()
                                    {
                                        set_lightbox_pan
                                            .set((px + (x - sx), py + (y - sy)));
                                    }
                                }
                                on:pointerup=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    let was_single = lightbox_pointers.with_untracked(|map| map.len()) == 1;
                                    let had_pinch = lightbox_pinch.get_untracked().is_some();
                                    let target_is_image = ev
                                        .target()
                                        .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                                        .map(|element| element.tag_name() == "IMG")
                                        .unwrap_or(false);
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                        if was_single
                                            && !had_pinch
                                            && !target_is_image
                                            && lightbox_zoom.get_untracked() <= 1.001
                                        {
                                            set_lightbox_images.set(Vec::new());
                                        }
                                    } else if lightbox_zoom.get_untracked() > 1.001 {
                                        if let Some((x, y)) = lightbox_pointers
                                            .with_untracked(|map| map.values().next().copied())
                                        {
                                            let (px, py) = lightbox_pan.get_untracked();
                                            set_lightbox_drag.set(Some((x, y, px, py)));
                                        }
                                    }
                                }
                                on:pointercancel=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                    }
                                }
                                on:pointerleave=move |ev: web_sys::PointerEvent| {
                                    let id = ev.pointer_id();
                                    lightbox_pointers.update(|map| {
                                        map.remove(&id);
                                    });
                                    let remaining = lightbox_pointers.with_untracked(|map| map.len());
                                    if remaining < 2 {
                                        lightbox_pinch.set(None);
                                    }
                                    if remaining == 0 {
                                        set_lightbox_drag.set(None);
                                    }
                                }
                            >
                                <img
                                    src=url
                                    alt=alt
                                    draggable="false"
                                    on:click=move |ev| ev.stop_propagation()
                                    style=move || {
                                        let zoom = lightbox_zoom.get();
                                        let (x, y) = lightbox_pan.get();
                                        format!("transform: translate({x}px, {y}px) scale({zoom});")
                                    }
                                    on:dblclick=move |ev| {
                                        ev.stop_propagation();
                                        if lightbox_zoom.get_untracked() > 1.001 {
                                            set_lightbox_zoom.set(1.0);
                                            set_lightbox_pan.set((0.0, 0.0));
                                        } else {
                                            set_lightbox_zoom.set(2.5);
                                            set_lightbox_pan.set((0.0, 0.0));
                                        }
                                    }
                                />
                            </div>
                            <figcaption>
                                {move || {
                                    let zoom = lightbox_zoom.get();
                                    if zoom > 1.001 {
                                        format!("{caption} — {} / {total} — {:.0} %", index + 1, zoom * 100.0)
                                    } else {
                                        format!("{caption} — {} / {total}", index + 1)
                                    }
                                }}
                            </figcaption>
                        </figure>
                        {if total > 1 {
                            Some(view! {
                                <button
                                    class="lightbox-nav next"
                                    aria-label="Image suivante"
                                    on:click=move |ev| {
                                        ev.stop_propagation();
                                        lightbox_pointers.set(HashMap::new());
                                        set_lightbox_index.update(|index| {
                                            *index = if *index + 1 >= next_total { 0 } else { *index + 1 };
                                        });
                                    }
                                >
                                    "›"
                                </button>
                            })
                        } else {
                            None
                        }}
                        <div class="lightbox-topbar">
                        <div class="lightbox-tools" on:click=|ev| ev.stop_propagation()>
                            <button
                                type="button"
                                title="Zoom arrière"
                                aria-label="Zoom arrière"
                                disabled=move || (lightbox_zoom.get() <= 1.001)
                                on:click=move |_| {
                                    let next = (lightbox_zoom.get_untracked() / 1.5).clamp(1.0, 5.0);
                                    set_lightbox_zoom.set(next);
                                    if next <= 1.001 {
                                        set_lightbox_pan.set((0.0, 0.0));
                                    }
                                }
                            >
                                "−"
                            </button>
                            <button
                                type="button"
                                title="Réinitialiser le zoom"
                                aria-label="Réinitialiser le zoom"
                                on:click=move |_| {
                                    set_lightbox_zoom.set(1.0);
                                    set_lightbox_pan.set((0.0, 0.0));
                                }
                            >
                                {move || format!("{:.0} %", lightbox_zoom.get() * 100.0)}
                            </button>
                            <button
                                type="button"
                                title="Zoom avant"
                                aria-label="Zoom avant"
                                disabled=move || (lightbox_zoom.get() >= 4.999)
                                on:click=move |_| {
                                    let next = (lightbox_zoom.get_untracked() * 1.5).clamp(1.0, 5.0);
                                    set_lightbox_zoom.set(next);
                                }
                            >
                                "+"
                            </button>
                        </div>
                        <button
                            class="overlay-close lightbox-close"
                            title="Fermer"
                            aria-label="Fermer"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                set_lightbox_images.set(Vec::new());
                            }
                        >{close_icon()}</button>
                        </div>
                    </div>
                })
            }}

            <div
                class="composer-fab-wrap"
                class:hidden=move || {
                    thread_open.get()
                        || view_open.get()
                        || profile_open.get()
                        || composer_open.get()
                        || search_open.get()
                        || notifications_open.get()
                        || lists_open.get()
                        || settings_open.get()
                        || !lightbox_images.get().is_empty()
                }
            >
                <button
                    class="composer-fab"
                    class:active=move || composer_open.get()
                    title="Composer"
                    aria-label="Composer"
                    on:click=move |_| {
                        set_composer_open.update(|open| *open = !*open);
                        if composer_open.get() {
                            set_composer_preview_mode.set(false);
                            set_edit_id.set(None);
                            set_composer_visibility.set("public".to_string());
                            if reply_to.get_untracked().is_none() && quote_to.get_untracked().is_none() {
                                set_composer_language.set(preferred_language());
                            }
                        }
                        set_search_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M12 20h9"></path>
                        <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path>
                    </svg>
                </button>
            </div>

            <nav class="bottom-nav">
                <button on:click=move |_| {
                    set_view_open.set(false);
                    set_view_pushed.set(false);
                    set_thread_open.set(false);
                    set_thread_pushed.set(false);
                    set_profile_open.set(false);
                    set_composer_open.set(false);
                    set_search_open.set(false);
                    set_notifications_open.set(false);
                    set_lists_open.set(false);
                    replace_app_url();
                    scroll_to_top();
                }>
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="m3 11 9-8 9 8v10a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"></path>
                    </svg>
                    "Accueil"
                </button>
                <button
                    class="profile-tab"
                    class:active=move || view_open.get()
                    on:click=move |_| {
                        if let Some(stored) = session.get() {
                            open_profile(
                                Some(stored.clone()),
                                stored.actor.clone(),
                                true,
                                set_view_open,
                                set_view_actor,
                                set_view_data,
                                set_view_status,
                                set_view_pushed,
                            );
                        }
                        set_profile_open.set(false);
                        set_composer_open.set(false);
                        set_search_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    {move || {
                        let initial = session
                            .get()
                            .map(|stored| actor_handle(&stored.actor))
                            .and_then(|handle| handle.chars().next())
                            .unwrap_or('?')
                            .to_uppercase()
                            .to_string();
                        match profile_avatar.get() {
                            Some(src) => view! {
                                <img class="avatar nav-avatar" src=src alt="" referrerpolicy="no-referrer" />
                            }
                            .into_any(),
                            None => view! {
                                <span class="avatar avatar-fallback nav-avatar">{initial}</span>
                            }
                            .into_any(),
                        }
                    }}
                    <span class="nav-name">
                        {move || {
                            let name = profile_name.get();
                            if name.trim().is_empty() {
                                session
                                    .get()
                                    .map(|stored| actor_handle(&stored.actor))
                                    .unwrap_or_default()
                            } else {
                                name
                            }
                        }}
                    </span>
                </button>
                <button
                    class:active=move || notifications_open.get()
                    on:click=move |_| {
                        set_notifications_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_search_open.set(false);
                        set_lists_open.set(false);
                        if notifications_open.get() {
                            load_notifications(
                                session.get(),
                                set_notifications,
                                set_notifications_unread,
                            );
                        }
                    }
                >
                    <span class="nav-icon-wrap">
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9"></path>
                            <path d="M13.73 21a2 2 0 0 1-3.46 0"></path>
                        </svg>
                        {move || (notifications_unread.get() > 0).then(|| {
                            let count = notifications_unread.get();
                            view! {
                                <span class="notif-badge">
                                    {if count > 99 { "99+".to_string() } else { count.to_string() }}
                                </span>
                            }
                        })}
                    </span>
                    "Notifs"
                </button>
                <button
                    class:active=move || search_open.get()
                    on:click=move |_| {
                        set_search_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_notifications_open.set(false);
                        set_lists_open.set(false);
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <circle cx="11" cy="11" r="7"></circle>
                        <path d="m20 20-3.5-3.5"></path>
                    </svg>
                    "Chercher"
                </button>
                <button
                    class:active=move || lists_open.get()
                    on:click=move |_| {
                        set_lists_open.update(|open| *open = !*open);
                        set_composer_open.set(false);
                        set_notifications_open.set(false);
                        set_search_open.set(false);
                        if lists_open.get() {
                            load_lists(
                                session.get(),
                                set_lists,
                                set_lists_status,
                                selected_list,
                            );
                        }
                    }
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
                        stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M8 6h13"></path>
                        <path d="M8 12h13"></path>
                        <path d="M8 18h13"></path>
                        <path d="M3 6h.01"></path>
                        <path d="M3 12h.01"></path>
                        <path d="M3 18h.01"></path>
                    </svg>
                    "Listes"
                </button>
            </nav>

            {move || hover_account.get().map(|actor| {
                let profile = hover_profile.get();
                let status = hover_status.get();
                let pos = hover_pos.get();
                let handle = profile
                    .as_ref()
                    .and_then(|value| value["handle"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| actor_address(&actor));
                let name = profile
                    .as_ref()
                    .and_then(|value| value["name"].as_str())
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| handle.clone());
                let icon = profile
                    .as_ref()
                    .and_then(|value| value["icon"].as_str())
                    .map(str::to_string);
                let initial = handle
                    .trim_start_matches('@')
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                let avatar = match icon {
                    Some(src) => view! {
                        <img class="avatar" src=src alt="" loading="lazy" referrerpolicy="no-referrer" />
                    }
                    .into_any(),
                    None => view! {
                        <span class="avatar avatar-fallback">{initial}</span>
                    }
                    .into_any(),
                };
                let summary = profile
                    .as_ref()
                    .and_then(|value| value["summary"].as_str())
                    .map(html_to_text)
                    .unwrap_or_default();
                let summary: String = summary.trim().chars().take(320).collect();
                let followers = profile
                    .as_ref()
                    .and_then(|value| value.pointer("/counts/followers"))
                    .and_then(Value::as_u64);
                let following_count = profile
                    .as_ref()
                    .and_then(|value| value.pointer("/counts/following"))
                    .and_then(Value::as_u64);
                let following = follow_states
                    .with(|states| states.get(&actor).copied())
                    .or_else(|| {
                        profile
                            .as_ref()
                            .and_then(|value| value["following"].as_bool())
                    })
                    .unwrap_or(false);
                let pending = follow_pending.get().as_deref() == Some(actor.as_str());
                let is_self = session
                    .get()
                    .map(|stored| stored.actor == actor)
                    .unwrap_or(false);
                let actor_open = actor.clone();
                let actor_follow = actor.clone();
                let actor_link = profile
                    .as_ref()
                    .and_then(|value| value["actor"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| actor.clone());
                let label = handle.clone();
                view! {
                    <div
                        class="account-hover-card"
                        style=format!("left:{:.0}px; top:{:.0}px;", pos.0, pos.1)
                        on:click=|ev| ev.stop_propagation()
                    >
                        <div class="hover-head">
                            {avatar}
                            <div class="who">
                                <button
                                    class="hover-name"
                                    on:click=move |_| {
                                        set_hover_account.set(None);
                                        set_hover_profile.set(None);
                                        set_hover_status.set(String::new());
                                        open_profile_cb.run(actor_open.clone());
                                    }
                                >
                                    {name}
                                </button>
                                <span class="handle">{handle}</span>
                            </div>
                        </div>
                        {(!summary.is_empty()).then(|| view! {
                            <p class="hover-bio">{summary}</p>
                        })}
                        <div class="hover-counts">
                            {followers.map(|count| view! { <span><strong>{count}</strong>" abonnés"</span> })}
                            {following_count.map(|count| view! { <span><strong>{count}</strong>" abonnements"</span> })}
                        </div>
                        <a
                            class="hover-original"
                            href=actor_link
                            target="_blank"
                            rel="noreferrer"
                            on:click=|ev| ev.stop_propagation()
                        >"Voir le profil original ↗"</a>
                        <div class="hover-actions">
                            {(!is_self).then(|| view! {
                                <button
                                    class="hover-follow"
                                    class:active=following
                                    disabled=pending
                                    on:click=move |_| {
                                        let profile_value = hover_profile.get();
                                        let currently_following = follow_states
                                            .with(|states| states.get(&actor_follow).copied())
                                            .or_else(|| {
                                                profile_value
                                                    .as_ref()
                                                    .and_then(|value| value["following"].as_bool())
                                            })
                                            .unwrap_or(false);
                                        toggle_follow_account(
                                            session.get(),
                                            actor_follow.clone(),
                                            label.clone(),
                                            currently_following,
                                            set_hover_status,
                                            set_items,
                                            follow_states,
                                            follow_pending,
                                        );
                                    }
                                >
                                    {move || if follow_pending.get().as_deref() == Some(actor.as_str()) {
                                        "…"
                                    } else if follow_states
                                        .with(|states| states.get(&actor).copied())
                                        .or_else(|| hover_profile.get().and_then(|value| value["following"].as_bool()))
                                        .unwrap_or(false)
                                    {
                                        "Se désabonner"
                                    } else {
                                        "S'abonner"
                                    }}
                                </button>
                            })}
                        </div>
                        {(!status.is_empty()).then(|| view! {
                            <p class="hover-status">{status}</p>
                        })}
                    </div>
                }
            })}

            {move || toast_message.get().map(|message| view! {
                <div
                    class="toast"
                    role="status"
                    on:click=move |_| set_toast_message.set(None)
                >
                    {message}
                </div>
            })}
        </main>
    }
    .into_any();

    view! {
        <style>{CSS}</style>
        <div class="screen" class:hidden=move || screen.get() != Screen::Loading>{loading}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Setup>{setup}</div>
        <div class="screen" class:hidden=move || screen.get() != Screen::Unlocked>{signed_in}</div>
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
