use super::common::*;
use super::navigation::*;
use super::timeline::*;

pub(super) fn search_accounts(
    session: Option<Session>,
    query: String,
    set_results: WriteSignal<Vec<Value>>,
    set_statuses: WriteSignal<Vec<Value>>,
    set_hashtags: WriteSignal<Vec<Value>>,
    set_status: WriteSignal<String>,
) {
    let generation = SEARCH_GEN.with(|cell| {
        let next = cell.get().wrapping_add(1);
        cell.set(next);
        next
    });
    if query.trim().is_empty() {
        set_results.set(Vec::new());
        set_statuses.set(Vec::new());
        set_hashtags.set(Vec::new());
        set_status.set(String::new());
        return;
    }
    let Some(session) = session else {
        return;
    };
    spawn_local(async move {
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            client.search_all(&query).await
        }
        .await;
        if SEARCH_GEN.with(|cell| cell.get()) != generation {
            return;
        }
        match result {
            Ok(value) => {
                let accounts = value["items"].as_array().cloned().unwrap_or_default();
                let statuses = value["statuses"].as_array().cloned().unwrap_or_default();
                let hashtags = value["hashtags"].as_array().cloned().unwrap_or_default();
                let empty = accounts.is_empty() && statuses.is_empty() && hashtags.is_empty();
                set_results.set(accounts);
                set_statuses.set(statuses);
                set_hashtags.set(hashtags);
                set_status.set(if empty {
                    "Aucun résultat.".to_string()
                } else {
                    String::new()
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

pub(super) fn toggle_follow_account(
    session: Option<Session>,
    actor: String,
    label: String,
    currently_following: bool,
    set_status: WriteSignal<String>,
    set_items: WriteSignal<Vec<Value>>,
    follow_states: RwSignal<HashMap<String, bool>>,
    follow_pending: RwSignal<Option<String>>,
) {
    let Some(session) = session else {
        return;
    };
    if follow_pending.get().as_deref() == Some(actor.as_str()) {
        return;
    }
    follow_pending.set(Some(actor.clone()));
    set_status.set(if currently_following {
        "Désabonnement…".to_string()
    } else {
        "Envoi de la demande…".to_string()
    });
    spawn_local(async move {
        let state_actor = actor.clone();
        let result = async {
            let mut client = Client::from_session(&session.relay, &session.actor, &session.token)?;
            if currently_following {
                client.unfollow(&actor).await?;
            } else {
                client.follow(&actor).await?;
                sleep_ms(1800).await;
            }
            client.timeline_for_list(current_timeline_list()).await
        }
        .await;
        follow_pending.set(None);
        match result {
            Ok(items) => {
                set_items.set(items);
                follow_states.update(|states| {
                    states.insert(state_actor, !currently_following);
                });
                set_status.set(if currently_following {
                    format!("Désabonné de {label}.")
                } else {
                    format!("Demande envoyée à {label}.")
                });
            }
            Err(error) => set_status.set(format!("Erreur : {error}")),
        }
    });
}

