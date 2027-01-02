pub(super) use anyhow::Result;
pub(super) use fedivers_core::{Client, MediaRef};
pub(super) use leptos::prelude::*;
pub(super) use rexie::{ObjectStore, Rexie, TransactionMode};
pub(super) use serde::{Deserialize, Serialize};
pub(super) use serde_json::Value;
pub(super) use sha2::{Digest, Sha256};
pub(super) use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};
pub(super) use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
pub(super) use wasm_bindgen_futures::{spawn_local, JsFuture};

pub(super) const DB_NAME: &str = "fedivers";
pub(super) const STORE: &str = "vault";
pub(super) const RECORD: &str = "identity";
pub(super) const IDENTITIES_RECORD: &str = "identities";
pub(super) const LEGACY_VAULT: &str = "session";
pub(super) const LEGACY_KEY: &str = "fedivers.session";

thread_local! {
    pub(super) static EMAIL_POLL: RefCell<Option<(String, i32)>> = RefCell::new(None);
    pub(super) static NOW_TICK: RefCell<Option<RwSignal<i64>>> = RefCell::new(None);
    pub(super) static TIMELINE_LIST: RefCell<Option<RwSignal<Option<i64>>>> = RefCell::new(None);
    pub(super) static SEARCH_GEN: Cell<u32> = const { Cell::new(0) };
    pub(super) static THREAD_FETCH_GEN: Cell<u32> = const { Cell::new(0) };
    pub(super) static EXPANDED_POSTS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Session {
    pub(super) relay: String,
    pub(super) actor: String,
    #[serde(default)]
    pub(super) token: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Loading,
    Setup,
    Unlocked,
}
