// SPDX-License-Identifier: AGPL-3.0-or-later
//! A phone waiting for approval. Called from the one test that has a display
//! (lockdown.rs).

use super::*;
use crate::dialogs::Ctx;
use alp_screen::api::ApiError;

fn refused() -> ApiError {
    ApiError {
        key: "api.unreachable".into(),
        message: "busy".into(),
        status: 0,
        retry_after: 0,
        index: None,
    }
}

pub fn run(ctx: &Ctx) {
    let stack = gtk4::Stack::new();
    for page in ["home", "lock"] {
        stack.add_named(&gtk4::Label::new(None), Some(page));
    }
    stack.set_visible_child_name("home");
    let open = Rc::new(Cell::new(true));
    let ui = PairUi::new(
        ctx.texts.clone(),
        ctx.client.clone(),
        ctx.tx.clone(),
        &stack,
        open.clone(),
    );
    let page = || stack.visible_child_name().unwrap().to_string();
    let phone = Pending {
        id: "7".into(),
        name: "Phone".into(),
        code: "12".into(),
        again: false,
    };
    let waiting = std::slice::from_ref(&phone);

    // Approved, and alpd is slow: the page stays, and so does the phone.
    ui.show_pending(waiting);
    assert_eq!(page(), "pair-approve");
    ui.answer("live/pair/approve");
    ui.show_pending(waiting);
    assert_eq!(page(), "pair-approve", "still busy with the answer");
    // It failed: the reason and the phone are still there.
    ui.handle(PairMsg::Answered("7".into(), true, Err(refused())));
    let why = ui.approve.note.label();
    ui.show_pending(waiting);
    assert_eq!(page(), "pair-approve", "the phone still waits");
    assert_eq!(ui.approve.note.label(), why);
    assert!(!why.is_empty());

    // Approved; the screen locks before the phone's password comes.
    ui.answer("live/pair/approve");
    open.set(false);
    stack.set_visible_child_name("lock");
    ui.locked();
    let pw = json!({"password": "abc"});
    ui.handle(PairMsg::Answered("7".into(), true, Ok(json!({}))));
    ui.handle(PairMsg::PhonePassword(0, Ok(pw.clone())));
    assert_eq!(
        (page().as_str(), ui.connected.code.label().as_str()),
        ("lock", "")
    );

    // Shown while signed in, forgotten at the lock.
    open.set(true);
    ui.handle(PairMsg::PhonePassword(0, Ok(pw.clone())));
    assert_ne!(page(), "pair-password", "asked for before the lock");
    ui.handle(PairMsg::PhonePassword(ui.locks.get(), Ok(pw)));
    assert_eq!(page(), "pair-password");
    // The password is behind the "?" (owner, 2026-12-30).
    assert!(ui.connected.ask.is_visible() && !ui.connected.more.is_visible());
    ui.connected.ask.emit_clicked();
    assert!(ui.connected.more.is_visible());
    ui.locked();
    assert_eq!(ui.connected.code.label(), "");

    // The code comes after the person went back: no timer, no code.
    stack.set_visible_child_name("home");
    ui.handle(PairMsg::Opened(Ok(
        json!({"uri": "alp:x", "expires_in": 300}),
    )));
    assert!(ui.tick.borrow().is_none() && ui.code.cells.borrow().is_none());

    // Remote access saved while the code shows: a new code is asked for.
    stack.set_visible_child_name("pair-qr");
    ui.code.left.set_label("old");
    ui.remote_changed();
    assert_eq!(ui.code.left.label(), ui.texts.t("pair.qr.making"));
    ui.close_qr();
    // Elsewhere it opens nothing.
    stack.set_visible_child_name("home");
    ui.remote_changed();
    assert_eq!(page(), "home");
}
