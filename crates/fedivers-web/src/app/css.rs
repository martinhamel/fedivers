pub(super) const CSS: &str = r#"
:root { color-scheme: light dark; --thread-line: #c2ad95; --thread-indent: .85rem; --thread-rail: .7rem; --thread-gutter: 1.7rem; }
* { box-sizing: border-box; }
img, video, iframe { max-width: 100%; }
body {
  margin: 0; min-height: 100vh; background: #f6f3ee; color: #1f1b16;
  font: 16px/1.55 system-ui, -apple-system, "Segoe UI", sans-serif;
}
.hidden { display: none !important; }
.app { max-width: 44rem; margin: 0 auto; padding: 1.5rem 1rem 3rem; }
.top { display: flex; align-items: center; justify-content: space-between; gap: .8rem; flex-wrap: wrap; margin-bottom: 1.2rem; }
.top-actions { display: flex; align-items: center; gap: .4rem; }
.logout-button { padding: .35rem .7rem; font-size: .78rem; border-radius: 999px; }
.btn-icon { display: inline-flex; align-items: center; justify-content: center; gap: .35rem; }
.ui-icon { width: 1rem; height: 1rem; flex: none; }
.composer-tabs button { display: inline-flex; align-items: center; gap: .3rem; }
.top-preferences { display: inline-flex; align-items: center; gap: .35rem; }
.top-preferences svg { width: 1rem; height: 1rem; flex: none; }
.settings-section { padding: .55rem 0 .8rem; border-bottom: 1px solid #e4dbcf; }
.settings-section:last-child { border-bottom: 0; padding-bottom: .2rem; }
.settings-section h3 { margin: .2rem 0 .3rem; font-size: .95rem; }
.settings-section .hint { margin: .15rem 0 .5rem; }
.settings-language-panel { margin: .2rem 0 .1rem; max-height: none; }
.settings-account-row { display: flex; align-items: center; justify-content: space-between; gap: .6rem; flex-wrap: wrap; margin-bottom: .6rem; }
.settings-account-row .muted { margin-left: 0; overflow-wrap: anywhere; }
.me { min-width: 0; }
.top strong { font-size: 1.35rem; letter-spacing: -.02em; }
.muted { color: #7a6a58; font-size: .92rem; margin-left: .5rem; }
.address { display: block; margin-left: 0; font-size: .82rem; overflow-wrap: anywhere; }
.app { padding-bottom: 7.5rem; }
.composer-fab-wrap { position: fixed; left: 50%; transform: translateX(-50%); bottom: 4.8rem; z-index: 31; width: min(44rem, 100vw); padding: 0 1rem; display: flex; justify-content: flex-end; pointer-events: none; box-sizing: border-box; }
.composer-fab { position: static; pointer-events: auto; width: 3.5rem; height: 3.5rem; border-radius: 50%; border: 0; background: #8a4b1f; color: #fff; display: flex; align-items: center; justify-content: center; box-shadow: 0 10px 28px rgb(0 0 0 / 28%); }
.composer-fab svg { width: 1.5rem; height: 1.5rem; }
.composer-fab.active { background: #6f3b18; }
.bottom-nav { position: fixed; left: 0; right: 0; bottom: 0; z-index: 30; display: flex; justify-content: center; gap: .2rem; padding: .4rem .5rem calc(.4rem + env(safe-area-inset-bottom)); background: rgb(246 243 238 / 96%); border-top: 1px solid #e4dbcf; backdrop-filter: blur(10px); }
.bottom-nav button { flex: 1; max-width: 11rem; border: 0; background: transparent; display: flex; flex-direction: column; align-items: center; gap: .15rem; padding: .35rem .2rem; font-size: .7rem; color: #5d4e3e; }
.bottom-nav button.active { color: #8a4b1f; }
.bottom-nav svg { width: 1.25rem; height: 1.25rem; }
.nav-avatar { width: 1.45rem; height: 1.45rem; font-size: .65rem; }
.nav-name { max-width: 7.5rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .7rem; }
.nav-icon-wrap { position: relative; display: inline-flex; }
.notif-badge {
  position: absolute; top: -.45rem; right: -.6rem; min-width: 1.05rem; height: 1.05rem;
  padding: 0 .25rem; border-radius: 999px; background: #d62828; color: #fff;
  font-size: .62rem; font-weight: 700; line-height: 1.05rem; text-align: center;
  box-shadow: 0 0 0 2px #f6f3ee;
}
.sheet-title { margin: .2rem 0 .4rem; font-size: 1.2rem; }
.notifications-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; margin-bottom: .4rem; }
.notifications-head .muted { margin-left: 0; }
.notif-read-all { padding: .25rem .55rem; font-size: .78rem; border-radius: 999px; }
.notifications-list { display: flex; flex-direction: column; }
.notification-row {
  display: flex; align-items: flex-start; gap: .65rem; width: 100%;
  padding: .65rem .4rem; border: 0; border-top: 1px solid #e4dbcf; border-radius: 0;
  background: transparent; color: inherit; text-align: left; cursor: pointer;
}
.notification-row.unread { background: #faf3ea; }
.notification-body { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: .15rem; }
.notification-text { font-size: .9rem; }
.notification-text strong { font-weight: 700; }
.notification-preview {
  color: #6b5a48; font-size: .84rem; display: -webkit-box;
  -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden;
}
.notification-preview:empty { display: none; }
.notification-row time { color: #7a6a58; font-size: .75rem; }
.notif-dot { width: .55rem; height: .55rem; border-radius: 50%; background: #8a4b1f; flex: none; margin-top: .35rem; }
.reply-target { display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; padding: .45rem .6rem; margin-bottom: .6rem; border-radius: 8px; background: #f3e7da; color: #8a4b1f; font-size: .82rem; }
.composer-head { margin-bottom: .35rem; }
.composer-options { display: flex; flex-wrap: wrap; align-items: center; gap: .45rem .9rem; margin: .55rem 0 .25rem; }
.composer-field { display: flex; align-items: center; flex-wrap: wrap; gap: .35rem; min-width: 0; }
.composer-field-label { flex: none; font-size: .6rem; font-weight: 700; letter-spacing: .05em; text-transform: uppercase; color: #7a6a58; }
.composer-chips { display: flex; flex-wrap: wrap; gap: .28rem; }
.composer-chip, .composer-language-button {
  display: inline-flex; align-items: center; gap: .28rem;
  border: 1px solid #d8ccbc; background: #fff; color: #5d4e3e;
  border-radius: 999px; padding: .24rem .55rem; font-size: .74rem; line-height: 1.25;
}
.composer-chip.active { background: #8a4b1f; border-color: #8a4b1f; color: #fff; }
.composer-language-button svg { width: .75rem; height: .75rem; flex: none; }
.composer-language-button.open svg { transform: rotate(180deg); }
.composer-language-code { font-size: .62rem; font-weight: 700; opacity: .65; text-transform: uppercase; }
.composer-language-panel { display: flex; flex-wrap: wrap; gap: .28rem; margin: .1rem 0 .4rem; padding: .45rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; max-height: 9rem; overflow-y: auto; }
.composer-language-chip { border: 1px solid transparent; background: transparent; color: inherit; border-radius: 999px; padding: .22rem .5rem; font-size: .74rem; }
.composer-language-chip.active { background: #8a4b1f; color: #fff; }
.composer-footer { display: flex; align-items: center; justify-content: space-between; gap: .6rem; flex-wrap: wrap; margin-top: .7rem; padding-top: .65rem; border-top: 1px solid #e4dbcf; }
.composer-actions { display: flex; align-items: center; gap: .45rem; margin-left: auto; }
.composer-actions button { padding: .44rem .95rem; border-radius: 999px; font-size: .86rem; }
.composer-submit { min-width: 5.5rem; }
.composer-status { margin: .45rem 0 0; }
.reply-target button { padding: .2rem .45rem; font-size: .75rem; }
.sheet { position: fixed; left: 50%; transform: translateX(-50%); bottom: 4.7rem; z-index: 29; width: min(44rem, calc(100vw - 1.5rem)); max-width: calc(100vw - 1.5rem); min-width: 0; max-height: 80vh; overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; margin: 0; box-shadow: 0 20px 60px rgb(0 0 0 / 22%); }
#composer-sheet textarea { min-height: 9.5rem; resize: vertical; }
.sheet-head {
  position: sticky; top: -1.1rem; z-index: 6;
  display: flex; align-items: center; justify-content: space-between; gap: 1rem;
  margin: -1.1rem -1.2rem .55rem;
  padding: 1.1rem 1.2rem .45rem;
  background: inherit; border-bottom: 1px solid #e4dbcf;
}
.sheet-head .sheet-title { margin: 0; }
.overlay-close {
  flex: none; width: 2.35rem; height: 2.35rem; padding: 0;
  display: inline-flex; align-items: center; justify-content: center;
  border-radius: 50%; border: 1px solid #d8ccbc; background: #fff; color: #5d4e3e;
  font-size: .84rem; font-weight: 600;
}
.overlay-close svg { width: 1.15rem; height: 1.15rem; }
.profile-view-head {
  position: sticky; top: 0; z-index: 6;
  display: flex; align-items: center; justify-content: space-between; gap: 1rem;
  padding: .65rem 1.1rem; border-bottom: 1px solid #e4dbcf;
  background: inherit;
}
.composer-tabs { display: flex; gap: .3rem; margin: .4rem 0 .6rem; border-bottom: 1px solid #e4dbcf; }
.composer-tabs button { border: 0; border-bottom: 2px solid transparent; border-radius: 0; background: transparent; padding: .45rem .75rem; color: #7a6a58; }
.composer-tabs button.active { color: #8a4b1f; border-bottom-color: #8a4b1f; font-weight: 600; }
.composer-preview { min-height: 4.2rem; padding: .65rem .75rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #fff; }
.composer-preview .post-content p:first-child { margin-top: 0; }
.composer-preview .post-content p:last-child { margin-bottom: 0; }
.composer-suggestions-anchor { position: relative; height: 0; z-index: 8; }
.composer-suggestions {
  position: absolute; margin: 0;
  border: 1px solid #e4dbcf; border-radius: 10px;
  background: #fffdf9; overflow: hidden; max-height: 14rem; overflow-y: auto;
  box-shadow: 0 14px 34px rgb(0 0 0 / 22%);
}
.composer-suggestion {
  display: flex; align-items: center; gap: .55rem; width: 100%;
  border: 0; border-radius: 0; background: transparent; padding: .45rem .65rem;
  text-align: left; color: inherit; cursor: pointer;
}
.composer-suggestion:hover, .composer-suggestion.active { background: #f3e7da; }
.composer-suggestion .avatar { width: 1.6rem; height: 1.6rem; flex: none; }
.composer-suggestion .who { display: flex; flex-direction: column; min-width: 0; }
.composer-suggestion .name { font-weight: 600; }
.composer-suggestion .handle { color: #7a6a58; font-size: .85rem; overflow: hidden; text-overflow: ellipsis; }
.composer-suggestion .tag { font-weight: 600; }
.composer-suggestion .count { color: #7a6a58; font-size: .82rem; margin-left: auto; }
.composer-upload {
  position: relative; display: inline-flex; align-items: center; gap: .35rem;
  width: fit-content; margin: 0; padding: .4rem .7rem;
  border: 1px solid #d8ccbc; border-radius: 999px; background: #fff;
  color: #5d4e3e; font-size: .8rem; cursor: pointer;
}
.composer-upload svg { width: 1rem; height: 1rem; flex: none; }
.composer-upload input[type="file"] {
  position: absolute; inset: 0; width: 100%; height: 100%;
  margin: 0; padding: 0; opacity: 0; cursor: pointer;
}
.composer-attachments { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr)); gap: .6rem; margin: .6rem 0; }
.composer-attachment { display: flex; flex-direction: column; gap: .65rem; margin: .6rem 0; padding: .65rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; }
.composer-attachments .composer-attachment { margin: 0; }
.composer-attachment-preview { position: relative; align-self: flex-start; max-width: 100%; }
.composer-attachment img { display: block; max-width: 100%; max-height: 16rem; width: auto; height: auto; border-radius: 8px; object-fit: contain; background: #fff; }
.composer-alt { display: block; width: 100%; margin: 0; }
.composer-alt textarea { width: 100%; min-height: 5.5rem; resize: vertical; font: inherit; }
.composer-remove {
  position: absolute; top: .4rem; right: .4rem; width: 2rem; height: 2rem;
  padding: 0; display: inline-flex; align-items: center; justify-content: center;
  border-radius: 50%; border: 1px solid transparent;
  background: rgb(0 0 0 / 65%); color: #fff;
}
.composer-remove svg { width: 1rem; height: 1rem; }
.profile-card { background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px; overflow: hidden; margin-bottom: 1rem; box-shadow: 0 10px 30px rgb(60 40 20 / 5%); }
.profile-banner { height: 9rem; background-size: cover; background-position: center; background-color: #d8c7b4; }
.profile-banner.placeholder { background-image: linear-gradient(120deg, #e8d8c4, #c9a77e); }
.profile-body { display: flex; align-items: flex-end; gap: .9rem; padding: 0 1.1rem .7rem; margin-top: -2.4rem; }
.profile-avatar .avatar { width: 5rem; height: 5rem; border: 3px solid #fffdf9; font-size: 1.6rem; }
.profile-avatar-zoom { cursor: zoom-in; }
.account-hover-card { position: fixed; z-index: 60; width: min(21rem, calc(100vw - 1rem)); padding: .8rem .9rem; border-radius: 12px; border: 1px solid #e4dbcf; background: #fffdf9; color: #1f1b16; box-shadow: 0 16px 40px rgb(0 0 0 / 24%); }
@media (hover: none), (pointer: coarse) { .account-hover-card, .reaction-hover-card, .relation-popover { display: none !important; } }
.hover-head { display: flex; align-items: center; gap: .6rem; }
.hover-head .who { display: flex; flex-direction: column; min-width: 0; flex: 1; }
.hover-name { border: 0; background: transparent; padding: 0; font: inherit; font-weight: 700; text-align: left; color: inherit; cursor: pointer; overflow-wrap: anywhere; }
.hover-name:hover { color: #8a4b1f; text-decoration: underline; }
.hover-head .handle { color: #7a6a58; font-size: .82rem; overflow-wrap: anywhere; }
.hover-bio { margin: .55rem 0 0; font-size: .84rem; color: #4b3f33; white-space: pre-line; overflow-wrap: anywhere; }
.hover-counts { display: flex; gap: .8rem; flex-wrap: wrap; margin-top: .5rem; color: #7a6a58; font-size: .78rem; }
.hover-counts strong { color: #1f1b16; }
.hover-original { display: inline-block; margin-top: .5rem; font-size: .8rem; color: #8a4b1f; text-decoration: none; }
.hover-original:hover { text-decoration: underline; }
.hover-actions { margin-top: .6rem; display: flex; gap: .5rem; }
.profile-handle-row { display: flex; align-items: center; gap: .35rem; flex-wrap: wrap; }
.profile-handle-row .muted { margin-left: 0; overflow-wrap: anywhere; }
.copy-handle { width: 1.8rem; height: 1.8rem; padding: 0; display: inline-flex; align-items: center; justify-content: center; border-radius: 50%; flex: none; }
.copy-handle .ui-icon { width: .9rem; height: .9rem; }
.profile-original { display: block; margin-top: .3rem; font-size: .82rem; color: #8a4b1f; text-decoration: none; }
.profile-original:hover { text-decoration: underline; }
.hover-follow { padding: .4rem .8rem; border-radius: 999px; border: 1px solid #8a4b1f; background: #8a4b1f; color: #fff; font-size: .82rem; cursor: pointer; }
.hover-follow.active { background: transparent; color: #8a4b1f; }
.hover-status { margin: .45rem 0 0; font-size: .78rem; color: #7a6a58; }
.hover-status:empty { display: none; }
.profile-meta { flex: 1; min-width: 0; padding-top: 2.5rem; }
.profile-meta h1 { font-size: 1.3rem; margin: 0; }
.profile-bio { margin-top: .4rem; font-size: .92rem; overflow-wrap: anywhere; }
.profile-bio p { margin: 0 0 .35rem; }
.profile-editor { padding: 0 1.1rem 1rem; }
.profile-preview { display: block; width: 5rem; height: 5rem; object-fit: cover; border-radius: 10px; border: 1px solid #e4dbcf; margin: -.3rem 0 .8rem; }
.profile-preview.wide { width: 100%; height: 7rem; }
.settings-image-block { display: flex; flex-direction: column; gap: .25rem; margin: -.3rem 0 .8rem; }
.settings-image-block .profile-preview { margin: 0; }
.settings-image-label, .settings-upload-title { display: block; margin: .3rem 0 .25rem; font-size: .66rem; font-weight: 700; letter-spacing: .05em; text-transform: uppercase; color: #7a6a58; }
.settings-upload-row { display: flex; align-items: center; gap: .5rem; flex-wrap: wrap; margin: .1rem 0 .55rem; }
.settings-upload-row .hint { margin: 0; }
.settings-image-block + .settings-upload-row { margin-top: -.35rem; }
.settings-upload { margin: 0; padding: .42rem .75rem; font-size: .82rem; }
.card, .post {
  background: #fffdf9; border: 1px solid #e4dbcf; border-radius: 16px;
  padding: 1.1rem 1.2rem; margin-bottom: 1rem;
  box-shadow: 0 10px 30px rgb(60 40 20 / 5%);
}
h1 { margin: 0 0 .4rem; font-size: 1.6rem; letter-spacing: -.03em; }
label { display: block; margin: .8rem 0; font-size: .92rem; color: #5d4e3e; }
input, textarea {
  display: block; width: 100%; margin-top: .3rem; padding: .6rem .7rem;
  border: 1px solid #d8ccbc; border-radius: 10px; background: #fff; color: inherit;
  font: inherit;
}
textarea { resize: vertical; }
button {
  padding: .55rem .9rem; border: 1px solid #d8ccbc; border-radius: 10px;
  background: #fff; color: inherit; font: inherit; cursor: pointer;
}
button.primary { background: #8a4b1f; border-color: #8a4b1f; color: #fff; }
button.danger { color: #9d2f2f; border-color: #e2baba; }
button:hover { filter: brightness(.97); }
button:disabled { opacity: .55; cursor: default; filter: none; }
details { margin-top: 1rem; color: #5d4e3e; }
summary { cursor: pointer; }
.hint { color: #7a6a58; font-size: .85rem; margin: -.3rem 0 .8rem; }
.status { min-height: 1.2rem; color: #8a4b1f; font-size: .9rem; }
.search-results { margin-top: .4rem; }
.hashtag-list { display: flex; flex-wrap: wrap; gap: .4rem; }
.search-section-title, .search-hashtags h2, .search-statuses h2 { margin: .9rem 0 .4rem; font-size: .95rem; }
.search-result { display: flex; align-items: center; gap: .7rem; padding: .6rem 0; border-top: 1px solid #e4dbcf; }
.search-result .who { flex: 1; min-width: 0; }
.search-result .name { display: block; font-weight: 600; overflow-wrap: anywhere; }
.search-result .handle { color: #7a6a58; font-size: .85rem; overflow-wrap: anywhere; }
.search-result button { flex: none; }
.address-line { display: flex; align-items: center; gap: .5rem; flex-wrap: wrap; margin: .4rem 0 .8rem; }
.address-line code { font-size: .85rem; overflow-wrap: anywhere; }
.settings { margin-top: 1.6rem; }
.settings button { margin-right: .4rem; margin-top: .3rem; }
.pair-box { margin-top: 1.2rem; padding-top: .8rem; border-top: 1px solid #e4dbcf; }
.pair-box h2 { font-size: 1rem; margin: .2rem 0 .4rem; }
.pair-row { display: flex; align-items: center; gap: .6rem; flex-wrap: wrap; margin: .7rem 0 .3rem; }
.pair-row button { margin: 0; }
.icon-button {
  display: inline-flex; align-items: center; justify-content: center;
  padding: .35rem; border-radius: 8px; color: #6b5a48;
}
.icon-button svg { width: 1.1rem; height: 1.1rem; display: block; }
.icon-stack { display: inline-flex; }
.icon-check { display: none; }
.icon-button.copied { color: #2f7a3f; }
.icon-button.copied .icon-copy { display: none; }
.icon-button.copied .icon-check { display: block; }
.pair-code {
  display: inline-block; padding: .5rem .8rem;
  border: 1px dashed #c9b9a5; border-radius: 10px; background: #fff;
  font: 600 1.05rem/1 ui-monospace, SFMono-Regular, Menlo, monospace;
  letter-spacing: .12em; user-select: all;
}
.post-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; margin-bottom: .45rem; }
.post-author { display: flex; align-items: center; gap: .5rem; min-width: 0; }
.avatar { width: 1.9rem; height: 1.9rem; border-radius: 50%; object-fit: cover; background: #e8ded2; flex: none; }
.avatar.small { width: 1.4rem; height: 1.4rem; font-size: .65rem; }
.bottom-nav .nav-avatar { width: 1.25rem; height: 1.25rem; font-size: .58rem; }
.bottom-nav .nav-name { line-height: 1.2; }
.post-stats { display: flex; align-items: center; flex-wrap: wrap; gap: .55rem; margin-top: .7rem; padding-top: .5rem; border-top: 1px solid #efe7dc; color: #7a6a58; font-size: .78rem; }
.post-stats button { padding: .25rem .55rem; font-size: .78rem; }
.post-stats .stat-button { border: 0; background: transparent; padding: 0; color: inherit; font: inherit; cursor: pointer; text-align: left; }
.post-stats .stat-button:hover { color: #8a4b1f; text-decoration: underline; }
.stat-hover-wrap { position: relative; display: inline-flex; }
.reaction-hover-card {
  position: absolute; left: 0; bottom: calc(100% + .45rem); z-index: 55;
  width: min(20rem, calc(100vw - 2rem)); max-height: 18rem; overflow: auto;
  padding: .65rem .75rem; border: 1px solid #e4dbcf; border-radius: 12px;
  background: #fffdf9; color: #1f1b16; box-shadow: 0 16px 40px rgb(0 0 0 / 24%);
}
.reaction-hover-card .status { min-height: 0; margin: .25rem 0 0; }
.reaction-hover-card .status:empty { display: none; }
.reaction-hover-card .reaction-list { margin-top: .35rem; }
.reaction-hover-card .reaction-row { padding: .35rem 0; }
.reaction-hover-card .reaction-row .avatar { width: 1.6rem; height: 1.6rem; }
.reaction-hover-card .reaction-row .name { font-size: .88rem; }
.meta-overlay { position: fixed; inset: 0; z-index: 35; display: flex; align-items: center; justify-content: center; padding: 1rem; background: rgb(31 27 22 / 45%); }
.meta-panel { width: 100%; max-width: min(26rem, 100%); min-width: 0; max-height: 55vh; overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; padding: .8rem .9rem 1rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
.meta-panel .thread-head h2 { font-size: 1.05rem; }
.meta-panel .reaction-row { padding: .35rem 0; }
.meta-panel .reaction-row .avatar { width: 1.6rem; height: 1.6rem; }
.meta-panel .reaction-row .name { font-size: .9rem; }
.meta-panel .reaction-row .handle { font-size: .75rem; }
.reaction-list { margin-top: .5rem; }
.reaction-row { display: flex; align-items: center; gap: .65rem; width: 100%; padding: .55rem 0; border: 0; border-top: 1px solid #e4dbcf; background: transparent; color: inherit; font: inherit; text-align: left; cursor: pointer; }
.reaction-row .who { display: flex; flex-direction: column; min-width: 0; }
.reaction-row .name { font-weight: 600; }
.reaction-row .handle { color: #7a6a58; font-size: .82rem; }
.post-stats button.post-action { width: 2rem; height: 2rem; padding: 0; display: inline-flex; align-items: center; justify-content: center; border-radius: 50%; }
.post-action svg { width: 1.05rem; height: 1.05rem; }
.post-action.like.active { color: #d62828; }
.post-action.like.active svg { fill: currentColor; }
.post-action.boost.active { color: #2f8a4c; }
.post-stats button.active { color: #8a4b1f; border-color: #c9a77e; background: #f8efe5; }
.post-stats .post-actions { display: inline-flex; align-items: center; gap: .55rem; flex: none; margin-left: auto; }
.post-stats .action-status { color: #8a4b1f; }
.stat-language { text-transform: uppercase; font-size: .68rem; border: 1px solid #e4dbcf; border-radius: 4px; padding: 0 .25rem; }
.boost-context { display: flex; align-items: center; gap: .45rem; flex-wrap: wrap; margin: 0 0 .55rem; color: #7a6a58; font-size: .85rem; }
.boost-context strong { color: #8a4b1f; }
.boost-context time { margin-left: auto; color: #8b7b69; font-size: .75rem; }
.link-preview { display: flex; gap: .7rem; margin-top: .65rem; padding: .6rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; color: inherit; text-decoration: none; }
.link-preview img { width: 7rem; height: 7rem; object-fit: cover; border-radius: 8px; flex: none; }
.link-preview-body { display: flex; flex-direction: column; gap: .2rem; min-width: 0; }
.link-preview .site { color: #8a4b1f; font-size: .72rem; text-transform: uppercase; letter-spacing: .05em; }
.link-preview strong { overflow-wrap: anywhere; }
.link-preview .description { color: #6b5a48; font-size: .85rem; display: -webkit-box; -webkit-line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
.youtube-embed { margin-top: .65rem; }
.video-compact { display: flex; align-items: center; gap: .55rem; padding: .5rem .6rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; }
.video-compact-play { flex: none; width: 2.2rem; height: 2.2rem; border-radius: 50%; border: 0; background: #8a4b1f; color: #fff; display: inline-flex; align-items: center; justify-content: center; font-size: .85rem; padding-left: .12rem; }
.video-compact-info { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: .1rem; }
.video-compact-info .site { color: #8a4b1f; font-size: .66rem; text-transform: uppercase; letter-spacing: .05em; }
.video-compact-info strong { font-size: .86rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.video-compact .youtube-watch { flex: none; padding: .3rem .55rem; font-size: .75rem; border: 1px solid #d8ccbc; border-radius: 999px; }
.youtube-card { border: 1px solid #e4dbcf; border-radius: 10px; overflow: hidden; background: #faf6f0; }
.youtube-thumb { position: relative; display: block; width: 100%; padding: 0; border: 0; background: #111; aspect-ratio: 16 / 9; cursor: pointer; overflow: hidden; }
.youtube-thumb img { width: 100%; height: 100%; object-fit: cover; display: block; opacity: .88; }
.youtube-play { position: absolute; top: 50%; left: 50%; transform: translate(-50%, -50%); width: 3.2rem; height: 3.2rem; border-radius: 50%; display: grid; place-items: center; padding-left: .2rem; background: rgb(0 0 0 / 65%); color: #fff; font-size: 1.2rem; }
.youtube-info { position: absolute; left: 0; right: 0; bottom: 0; display: flex; flex-direction: column; gap: .15rem; padding: .8rem .8rem .55rem; text-align: left; color: #fff; background: linear-gradient(transparent, rgb(0 0 0 / 80%)); }
.youtube-info .site { font-size: .7rem; text-transform: uppercase; letter-spacing: .05em; }
.youtube-info strong { font-size: .92rem; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.youtube-watch { display: block; padding: .45rem .7rem; font-size: .8rem; color: #8a4b1f; text-decoration: none; }
.youtube-player { display: block; width: 100%; aspect-ratio: 16 / 9; border: 0; border-radius: 10px; background: #000; }
.quote-card { margin-top: .6rem; padding: .65rem .75rem; border: 1px solid #e4dbcf; border-left: 4px solid #c9a77e; border-radius: 10px; background: #faf6f0; }
.quote-head { display: flex; align-items: center; gap: .45rem; margin-bottom: .4rem; }
.quote-label { font-size: .65rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .08rem .4rem; }
.quote-card .post-content { font-size: .9rem; }
.quote-card .media-grid { grid-template-columns: repeat(auto-fit, minmax(6rem, 1fr)); }
.avatar-fallback { display: inline-flex; align-items: center; justify-content: center; color: #8a4b1f; font-weight: 700; font-size: .8rem; }
.author { color: #8a4b1f; font-weight: 600; text-decoration: none; overflow-wrap: anywhere; }
.author-name { color: #1f1b16; font-weight: 700; }
.author-handle { color: #8a4b1f; font-size: .85em; font-weight: 500; margin-left: .35rem; }
.author:hover { text-decoration: underline; }
.post-content-wrap { min-width: 0; }
.post-content { overflow-wrap: anywhere; min-width: 0; }
.post-content.clamped {
  max-height: 10.5rem; overflow: hidden;
  -webkit-mask-image: linear-gradient(to bottom, #000 70%, transparent 100%);
  mask-image: linear-gradient(to bottom, #000 70%, transparent 100%);
}
.read-more {
  display: inline-block; margin: .25rem 0 0; padding: 0;
  border: 0; background: transparent; color: #8a4b1f;
  font: inherit; font-size: .85rem; font-weight: 600; cursor: pointer;
}
.read-more:hover { text-decoration: underline; filter: none; }
.post-content pre { max-width: 100%; overflow-x: auto; }
.post-content table { display: block; max-width: 100%; overflow-x: auto; }
.post-content a.mention-link { display: inline-flex; align-items: center; gap: .25rem; padding: .02rem .4rem .02rem .12rem; border-radius: 999px; background: #f3e7da; text-decoration: none; vertical-align: baseline; }
.mention-avatar { width: 1.15em; height: 1.15em; border-radius: 50%; object-fit: cover; flex: none; display: inline-block; }
.mention-name { font-weight: 600; }
.toast { position: fixed; left: 50%; bottom: calc(5.4rem + env(safe-area-inset-bottom)); transform: translateX(-50%); z-index: 80; max-width: min(28rem, calc(100vw - 2rem)); padding: .7rem 1rem; border-radius: 999px; background: rgb(31 27 22 / 95%); color: #fff; font-size: .86rem; text-align: center; box-shadow: 0 12px 32px rgb(0 0 0 / 38%); cursor: pointer; }
.post-content p { margin: 0 0 .5rem; }
.post-content p:last-child { margin-bottom: 0; }
.post-content a { color: #8a4b1f; }
.post.clickable { cursor: pointer; }
.post.clickable:hover { border-color: #c9b9a5; }
.post-meta { display: flex; align-items: center; gap: .5rem; }
.thread-badge { display: inline-flex; align-items: center; gap: .22rem; font-size: .68rem; text-transform: uppercase; letter-spacing: .07em; color: #8a4b1f; background: #f3e7da; border-radius: 999px; padding: .1rem .45rem; }
.thread-badge svg, .boost-label svg { width: .8rem; height: .8rem; flex: none; }
.boost-label { display: inline-flex; align-items: center; gap: .22rem; }
.reply-context { color: #8a4b1f; font-size: .8rem; margin: 0 0 .4rem; }
.thread-summary { margin: 0 0 .6rem; padding: .5rem .65rem; border: 1px solid #e4dbcf; border-radius: 10px; background: #faf6f0; }
.thread-summary-title { display: block; margin-bottom: .3rem; color: #8a4b1f; font-size: .72rem; font-weight: 700; text-transform: uppercase; letter-spacing: .06em; }
.thread-summary-list { display: flex; flex-direction: column; gap: .2rem; }
.thread-summary-item { display: flex; align-items: center; gap: .5rem; padding: .2rem .25rem; border-radius: 8px; color: inherit; text-decoration: none; }
.thread-summary-item:hover { background: #f1e7db; }
.thread-summary-item.current { background: #f3e7da; }
.thread-summary-text { display: flex; flex-direction: column; min-width: 0; gap: .05rem; }
.thread-summary-text strong { font-size: .82rem; }
.thread-summary-excerpt { color: #6b5a48; font-size: .78rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.thread-overlay { position: fixed; inset: 0; z-index: 20; display: flex; justify-content: center; padding: 1rem 1rem calc(6.5rem + env(safe-area-inset-bottom)); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; background: rgb(31 27 22 / 45%); }
.thread-overlay.above-profile { z-index: 28; }
.thread-panel { width: 100%; max-width: min(44rem, 100%); min-width: 0; max-height: calc(100vh - 8rem); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; padding: 1rem 1.1rem 1.6rem; border-radius: 16px; background: #f6f3ee; box-shadow: 0 20px 60px rgb(0 0 0 / 25%); }
.thread-head { display: flex; align-items: center; justify-content: space-between; gap: 1rem; margin-bottom: .4rem; }
.thread-panel .thread-head {
  position: sticky; top: -1rem; z-index: 6;
  margin: -1rem -1.1rem .55rem;
  padding: 1rem 1.1rem .5rem;
  background: #f6f3ee; border-bottom: 1px solid #e4dbcf;
}
.meta-panel .thread-head {
  position: sticky; top: -.8rem; z-index: 6;
  margin: -.8rem -.9rem .45rem;
  padding: .8rem .9rem .45rem;
  background: #f6f3ee; border-bottom: 1px solid #e4dbcf;
}
.thread-head h2 { margin: 0; font-size: 1.25rem; min-width: 0; overflow-wrap: anywhere; }
.lightbox { position: fixed; inset: 0; z-index: 40; display: flex; align-items: center; justify-content: center; padding: .4rem .3rem calc(.4rem + env(safe-area-inset-bottom)); overflow: hidden; background: rgb(0 0 0 / 92%); }
.lightbox figure { margin: 0; width: 100%; max-width: 100vw; height: 100%; max-height: calc(100vh - .8rem); min-width: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: .3rem; }
.lightbox-stage {
  width: 100%; max-width: 100vw; height: 100%; max-height: calc(100vh - 3.6rem); flex: 1 1 auto; min-height: 0;
  display: flex; align-items: center; justify-content: center;
  overflow: hidden; touch-action: none; user-select: none; cursor: zoom-in;
}
.lightbox-stage.zoomed { cursor: grab; }
.lightbox-stage.zoomed:active { cursor: grabbing; }
.lightbox img {
  max-width: 100%; max-height: 100%; width: auto; height: auto; object-fit: contain;
  border-radius: 8px; background: #111; will-change: transform;
  transform-origin: center center; transition: transform .12s ease-out;
}
.lightbox-stage.zoomed img { transition: none; }
.lightbox figcaption { color: #f0e8dc; font-size: .82rem; text-align: center; flex: none; max-width: 96vw; }
.lightbox-topbar {
  position: fixed; left: 1rem; right: 1rem; top: calc(.8rem + env(safe-area-inset-top)); z-index: 41;
  display: flex; align-items: flex-start; justify-content: space-between; gap: 1rem;
  pointer-events: none;
}
.lightbox-topbar > * { pointer-events: auto; }
.lightbox-tools {
  display: flex; gap: .35rem; padding: .3rem; border-radius: 999px;
  background: rgb(0 0 0 / 55%);
}
.lightbox-close {
  width: 2.6rem; height: 2.6rem; padding: 0;
  border: 1px solid rgb(255 255 255 / 25%); background: rgb(0 0 0 / 55%);
  color: #fff; font-weight: 600;
}
.lightbox-tools button { min-width: 2.4rem; padding: .45rem .65rem; border-radius: 999px; border: 1px solid rgb(255 255 255 / 25%); background: rgb(255 255 255 / 14%); color: #fff; font-weight: 600; }
.lightbox-tools button:disabled { opacity: .4; }
.lightbox-nav { position: fixed; top: 50%; transform: translateY(-50%); z-index: 41; width: 2.8rem; height: 2.8rem; border-radius: 50%; border: 0; background: rgb(255 255 255 / 18%); color: #fff; font-size: 1.9rem; line-height: 1; }
.lightbox-nav.prev { left: 1rem; }
.lightbox-nav.next { right: 1rem; }
.lightbox .thread-close { z-index: 41; }
.profile-overlay { position: fixed; inset: 0; z-index: 25; display: flex; justify-content: center; padding: 1rem 1rem calc(6.5rem + env(safe-area-inset-bottom)); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; background: rgb(31 27 22 / 45%); }
.profile-view-card { width: 100%; max-width: min(44rem, 100%); min-width: 0; max-height: calc(100vh - 7.5rem); overflow-y: auto; overflow-x: hidden; overscroll-behavior: contain; margin: 0; }
.share-item { margin-bottom: .7rem; }
.profile-close { margin: 0 1.1rem 1rem; }
.profile-stats { display: flex; gap: 1rem; flex-wrap: wrap; padding: 0 1.1rem .6rem; color: #7a6a58; font-size: .82rem; }
.profile-stats strong { color: #1f1b16; }
.profile-stat { background: none; border: 0; padding: .1rem .2rem; color: inherit; font: inherit; cursor: pointer; border-radius: 6px; }
.profile-stat:hover { text-decoration: underline; }
.relation-stat { position: relative; display: inline-block; padding-bottom: .35rem; margin-bottom: -.35rem; }
.relation-popover {
  position: absolute; left: 0; top: calc(100% - .3rem); z-index: 40;
  width: min(24rem, 78vw); max-height: 20rem; overflow: auto;
  padding: .4rem .75rem; border-radius: 12px; border: 1px solid #e4dbcf;
  background: #fffdf9; color: #1f1b16; box-shadow: 0 12px 32px rgb(0 0 0 / 18%);
  font-size: .9rem;
}
.account-row { cursor: pointer; }
.account-list { max-height: 24rem; overflow: auto; }
.profile-actions { display: flex; align-items: center; gap: .8rem; flex-wrap: wrap; padding: .2rem 1.1rem .7rem; }
.profile-tabs { display: flex; gap: .1rem; padding: 0 .6rem; border-bottom: 1px solid #e4dbcf; overflow-x: auto; scrollbar-width: none; }
.profile-tabs::-webkit-scrollbar { display: none; }
.profile-tabs button { flex: 1 1 auto; min-width: 0; border: 0; border-bottom: 2px solid transparent; background: transparent; padding: .5rem .16rem; color: #7a6a58; font-size: .76rem; line-height: 1.2; text-align: center; white-space: nowrap; }
.profile-tabs button.active { color: #8a4b1f; border-bottom-color: #8a4b1f; }
.profile-account { margin: .2rem 1.1rem 1rem; }
.profile-accounts { margin: .2rem 1.1rem .6rem; }
.section-label { display: block; margin-bottom: .35rem; color: #8a4b1f; font-size: .72rem; font-weight: 700; text-transform: uppercase; letter-spacing: .06em; }
.account-switch-list { display: flex; flex-direction: column; gap: .35rem; }
.account-switch { display: flex; align-items: center; gap: .6rem; flex-wrap: wrap; width: 100%; text-align: left; padding: .45rem .65rem; border-radius: 10px; }
.account-switch.current { background: #f3e7da; }
.account-switch-name { font-weight: 700; }
.account-switch-handle { color: #7a6a58; font-size: .8rem; }
.account-switch-badge { margin-left: auto; font-size: .7rem; text-transform: uppercase; letter-spacing: .05em; color: #8a4b1f; }
.linked-emails { list-style: none; margin: .4rem 0 .7rem; padding: 0; display: flex; flex-direction: column; gap: .35rem; }
.linked-email-item { display: flex; align-items: center; }
.linked-email { display: inline-flex; align-items: center; gap: .35rem; padding: .3rem .7rem; border-radius: 999px; background: #f3e7da; color: #5d4e3e; font-size: .88rem; overflow-wrap: anywhere; }
.linked-email-icon { display: inline-flex; align-items: center; flex: none; }
.linked-email-icon .ui-icon { width: .9rem; height: .9rem; }
.linked-email-item.featured .linked-email { background: #8a4b1f; color: #fff; font-weight: 700; font-size: .98rem; }
.profile-posts { padding: .7rem 1.1rem 1.3rem; }
.profile-posts .post { margin-bottom: .7rem; }
.search-result .who { cursor: pointer; }

.thread-post {
  display: block;
  background: transparent; border: 0; border-radius: 0; box-shadow: none;
  padding: .25rem 0 .55rem var(--thread-gutter); margin: 0; position: relative;
}
.thread-post .post-author .avatar { width: 2rem; height: 2rem; }
.thread-body { min-width: 0; }
.thread-post .post-head { margin-bottom: .2rem; }
.thread-node { position: relative; }
/* Le rail s'arrête au connecteur du dernier enfant pour ne pas prolonger
   une ligne dans le vide sous la dernière réponse. */
.thread-node.has-children > .thread-post::before {
  content: ""; position: absolute; left: calc(var(--thread-rail) - 1px); top: 1.25rem; bottom: 0;
  width: 2px; background: var(--thread-line);
}
.thread-node.has-children > .thread-post::after {
  content: ""; position: absolute;
  left: calc(var(--thread-rail) - 1px); top: 1.25rem;
  width: calc(var(--thread-gutter) - var(--thread-rail) + 1px);
  height: 2px; background: var(--thread-line);
}
.thread-node.collapsed.has-children > .thread-post::before { display: none; }
.thread-children > .thread-node::before {
  content: ""; position: absolute; z-index: 1;
  left: calc(var(--thread-rail) - var(--thread-indent) - 1px);
  top: 0; bottom: 0;
  width: 2px; background: var(--thread-line);
}
.thread-children > .thread-node:last-child::before {
  bottom: auto; height: calc(1.25rem + 2px);
}
.thread-collapse {
  position: absolute; left: calc(var(--thread-rail) - .55rem); top: .7rem; z-index: 1;
  width: 1.1rem; height: 1.1rem; padding: 0; display: flex;
  align-items: center; justify-content: center; line-height: 1;
  border: 2px solid var(--thread-line); border-radius: 50%;
  background: #fffdf9; color: #8a4b1f; font-size: .8rem; cursor: pointer;
}
.thread-collapse:hover { border-color: #8a4b1f; }
.thread-children { margin-left: var(--thread-indent); }
.thread-children.single { --thread-indent: 0rem; margin-left: 0; }
.thread-children.collapsed { display: none; }
.thread-children > .thread-node::after {
  content: ""; position: absolute; z-index: 1;
  left: calc(var(--thread-rail) - var(--thread-indent) - 1px);
  top: 1.25rem;
  width: calc(var(--thread-indent) + var(--thread-gutter) - var(--thread-rail) + 1px);
  height: 2px; background: var(--thread-line);
}
@keyframes thread-arrive {
  from { opacity: 0; transform: translateY(6px); }
  to { opacity: 1; transform: none; }
}
.thread-post.arriving { animation: thread-arrive .7s cubic-bezier(0.22, 0.61, 0.36, 1) both; }
@media (prefers-reduced-motion: reduce) {
  .thread-post.arriving { animation: none; }
}
.thread-post.focus { background: #f7eadc; border-radius: 10px; box-shadow: none; }
.media-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr)); align-items: start; gap: .45rem; margin-top: .65rem; }
.media-grid a { display: block; }
.media-grid a { display: flex; justify-content: center; }
.media-grid img { display: block; width: auto; max-width: 100%; max-height: 22rem; height: auto; object-fit: contain; border-radius: 10px; border: 1px solid #e4dbcf; background: #f0ebe4; }
.post time { color: #8b7b69; font-size: .78rem; white-space: nowrap; }

.timeline-picker { display: flex; align-items: center; gap: .4rem; overflow-x: auto; padding: .1rem 0 .6rem; margin-bottom: .1rem; scrollbar-width: none; }
.timeline-picker::-webkit-scrollbar { display: none; }
.timeline-picker button { flex: none; border: 1px solid #e1d6c7; background: #fbf8f3; color: #5d4e3e; border-radius: 999px; padding: .32rem .75rem; font-size: .82rem; white-space: nowrap; }
.timeline-picker button.active { background: #8a4b1f; border-color: #8a4b1f; color: #fff; }
.list-create-form { display: flex; gap: .5rem; align-items: flex-end; margin: .4rem 0; }
.list-create-form label { flex: 1; margin: 0; }
.lists-list { display: flex; flex-direction: column; gap: .55rem; margin-top: .5rem; }
.list-row { border: 1px solid #e4dbcf; border-radius: 12px; padding: .6rem .7rem; background: #fbf8f3; }
.list-row.active { border-color: #c58a5a; background: #faf1e6; }
.list-row-head { display: flex; align-items: center; justify-content: space-between; gap: .6rem; flex-wrap: wrap; }
.list-row-title { display: flex; align-items: baseline; gap: .4rem; min-width: 0; }
.list-row-title .muted { margin-left: 0; font-size: .78rem; }
.list-row-actions, .list-manage-actions { display: flex; gap: .35rem; flex-wrap: wrap; }
.list-row-actions button, .list-manage-actions button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-manage { margin-top: .6rem; border-top: 1px solid #e4dbcf; padding-top: .55rem; display: flex; flex-direction: column; gap: .5rem; }
.list-accounts, .list-add-results { display: flex; flex-direction: column; gap: .3rem; }
.list-account { display: flex; align-items: center; gap: .5rem; min-width: 0; }
.list-account .who { flex: 1; min-width: 0; display: flex; flex-direction: column; line-height: 1.25; }
.list-account .name { font-size: .86rem; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.list-account .handle { font-size: .76rem; color: #7a6a58; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.list-account button { padding: .22rem .55rem; font-size: .76rem; border-radius: 999px; flex: none; }
.list-account button:disabled { opacity: .6; }
.list-add-form { display: flex; gap: .4rem; margin: 0; }
.list-add-form input { flex: 1; min-width: 0; margin: 0; }
.list-add-form button { flex: none; padding: .35rem .7rem; }
.list-picker { margin: .55rem 0 .2rem; border: 1px solid #e4dbcf; border-radius: 10px; padding: .55rem .65rem; background: #fbf8f3; }
.list-picker-title { font-size: .86rem; font-weight: 600; color: #5d4e3e; }
.list-picker-empty { display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; }
.list-picker-empty .hint { margin: .45rem 0 .1rem; }
.list-picker-empty button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-picker-list { display: flex; flex-wrap: wrap; gap: .35rem; margin-top: .5rem; }
.list-picker-list button { padding: .28rem .6rem; font-size: .78rem; border-radius: 999px; }
.list-picker-list button.selected { background: #f3e7da; border-color: #c58a5a; color: #8a4b1f; }

@media (prefers-color-scheme: dark) {
  :root { --thread-line: #7a5f47; }
  body { background: #12100e; color: #f0e9df; }
  .card, .post, .profile-card, .profile-view-card, .sheet, .meta-panel, .thread-panel {
    background: #1c1916; border-color: #3a332c;
    box-shadow: 0 10px 30px rgb(0 0 0 / 35%);
  }
  h1, .post-stats strong, .profile-stats strong { color: #f0e9df; }
  .muted, .hint, .post time, .post-stats, .profile-stats, .search-result .handle,
  .reaction-row .handle, .link-preview .description, .post-content, .profile-bio {
    color: #c9b8a4;
  }
  input, textarea, select, .composer-preview {
    background: #24201b; border-color: #4a4036; color: #f0e9df;
  }
  .composer-tabs { border-color: #3a332c; }
  .composer-tabs button.active { color: #e2a36e; border-bottom-color: #e2a36e; }
  .composer-footer { border-color: #3a332c; }
  .composer-field-label { color: #c9b8a4; }
  .composer-chip, .composer-language-button { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  .composer-chip.active, .composer-language-chip.active { background: #a8582a; border-color: #a8582a; color: #fff; }
  .composer-language-panel { background: #24201b; border-color: #3a332c; }
  .settings-section { border-color: #3a332c; }
  .settings-image-label, .settings-upload-title { color: #c9b8a4; }
  .video-compact { background: #24201b; border-color: #3a332c; }
  .video-compact-info .site { color: #e2a36e; }
  .video-compact .youtube-watch { border-color: #4a4036; }
  input::placeholder, textarea::placeholder { color: #8f8070; }
  button { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  button.primary { background: #a8582a; border-color: #a8582a; color: #fff; }
  button.danger { color: #f0a0a0; border-color: #6a3a3a; }
  .read-more { color: #e2a36e; background: transparent; }
  .author, .author-handle, .post-content a, .profile-tabs button.active, .stat-button:hover,
  .bottom-nav button.active, .icon-button.copied { color: #e2a36e; }
  .author-name { color: #f0e9df; }
  .bottom-nav { background: rgb(18 16 14 / 96%); border-color: #3a332c; }
  .bottom-nav button { color: #c9b8a4; }
  .profile-banner.placeholder { background-image: linear-gradient(120deg, #2a241e, #45372a); }
  .quote-card, .link-preview, .pair-code, .youtube-card, .account-hover-card, .thread-summary, .relation-popover, .composer-attachment, .reaction-hover-card, .composer-suggestions { background: #24201b; border-color: #3a332c; }
  .composer-suggestion:hover, .composer-suggestion.active { background: #332820; }
  .composer-suggestion .handle, .composer-suggestion .count { color: #c9b8a4; }
  .reaction-hover-card { color: #f0e9df; }
  .composer-attachment img { background: #12100e; }
  .composer-upload, .composer-remove { background: #24201b; border-color: #4a4036; color: #f0e9df; }
  .account-hover-card, .relation-popover { color: #f0e9df; }
  .hover-head .handle, .hover-bio, .hover-counts, .hover-status { color: #c9b8a4; }
  .hover-counts strong { color: #f0e9df; }
  .hover-original, .hover-name:hover, .hover-follow.active { color: #e2a36e; }
  .hover-follow.active { border-color: #e2a36e; }
  .thread-summary-item:hover, .thread-summary-item.current { background: #332820; }
  .notification-row { border-color: #3a332c; }
  .notification-row.unread { background: #2a221b; }
  .notification-preview, .notification-row time { color: #c9b8a4; }
  .notif-dot { background: #e2a36e; }
  .notif-badge { box-shadow: 0 0 0 2px #12100e; }
  .thread-summary-excerpt { color: #c9b8a4; }
  .youtube-watch { color: #d99a6c; }
  .media-grid img { border-color: #3a332c; background: #0d0c0b; }
  .reply-context, .thread-summary-title { color: #e2a36e; }
  .quote-label, .thread-badge, .post-content a.mention-link { color: #e2a36e; background: #332820; }
  .toast { background: #f0e9df; color: #1f1b16; }
  .profile-tabs, .search-result, .post-stats, .reaction-row, .address-line {
    border-color: #3a332c;
  }
  .post.clickable:hover { border-color: #6b5a48; }
  .avatar, .avatar-fallback { background: #332a23; color: #e2a36e; }
  .status, .action-status { color: #e2a36e; }
  .thread-overlay, .profile-overlay, .meta-overlay { background: rgb(0 0 0 / 70%); }
  .sheet-head, .profile-view-head, .thread-panel .thread-head, .meta-panel .thread-head { border-color: #3a332c; }
  .overlay-close { background: #24201b; color: #f0e9df; border-color: #4a4036; }
  .thread-panel .thread-head, .meta-panel .thread-head { background: #1c1916; }
  .thread-post { background: transparent; border-color: transparent; box-shadow: none; }
  .thread-post.focus { background: #2a221b; border-color: transparent; box-shadow: none; }
  .thread-collapse { background: #1c1916; color: #e2a36e; }
  .search-result button, .profile-actions button, .settings button { color: #f0e9df; }
  .search-result button:disabled, .profile-actions button:disabled { opacity: .5; }
  .timeline-picker button, .list-row, .list-picker { background: #1c1916; border-color: #3a332c; color: #e8ddd0; }
  .timeline-picker button.active { background: #a8582a; border-color: #a8582a; color: #fff; }
  .list-row.active { background: #2a221b; border-color: #a8582a; }
  .list-manage { border-color: #3a332c; }
  .list-account .handle { color: #c9b8a4; }
  .list-picker-title { color: #e8ddd0; }
  .list-picker-list button.selected { background: #332820; border-color: #e2a36e; color: #e2a36e; }
}
"#;

