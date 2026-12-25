// app.selectOption on the host: what it refuses, and what it asks the helper for.

#[cfg(unix)]
#[tokio::test]
async fn select_option_needs_the_helper_and_a_drop_down() {
    let rig = FreezeRig::start(10, false).await;
    let context = startup_ctx_from(bound_ctx());
    let args = json!({"elementRef": rig.button, "title": "Red"});
    let missing = rig
        .engine
        .call(context.clone(), AppMethod::SelectOption, args.clone())
        .await
        .expect_err("a direct driver has no helper");
    assert_eq!((missing.code(), missing.effect()), ("unsupported", Effect::NotSent));
    let said = format!("{missing:?}");
    assert!(
        !said.contains("needs the macOS computer use helper"),
        "a Mac that runs computer use is not told to get a macOS helper: {said}"
    );
    let reason = if cfg!(target_os = "macos") {
        "without the computer use helper"
    } else {
        "only on macOS"
    };
    assert!(said.contains(reason), "{said}");
    assert!(said.contains("app.setValue(target, title)"), "{said}");

    let key = CuaAppEngine::bound_key(&context).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    let refused = |inner: &mut Inner, args: &Value| {
        CuaAppEngine::option_params(inner, &context, &key, args)
            .unwrap_err()
            .code()
    };
    assert_eq!(refused(&mut inner, &args), "invalid_target", "a plain button");
    assert_eq!(
        refused(&mut inner, &json!({"elementRef": rig.button, "title": " "})),
        "invalid_argument"
    );
    assert_eq!(refused(&mut inner, &json!({"title": "Red"})), "stale_reference");
    for element in inner
        .bound
        .get_mut(&key)
        .unwrap()
        .elements_by_token
        .as_mut()
        .unwrap()
        .values_mut()
    {
        element.role = "AXPopUpButton".into();
    }
    let sent = CuaAppEngine::option_params(&mut inner, &context, &key, &args).unwrap();
    assert_eq!(sent["role"], "AXPopUpButton");
    assert_eq!(sent["match"], "exact");
    assert_eq!(sent["frame"], json!({"x": 20.0, "y": 20.0, "w": 80.0, "h": 30.0}));
    assert_eq!(sent["windowId"], 7);
}

#[cfg(unix)]
#[tokio::test]
async fn a_drop_down_read_before_another_input_is_refused() {
    let rig = FreezeRig::start(10, false).await;
    let context = startup_ctx_from(bound_ctx());
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let args = json!({"elementRef": rig.button, "title": "Red"});
    let params = async || {
        let mut inner = rig.engine.inner.lock().await;
        let bound = inner.bound.get_mut(&key).unwrap();
        for element in bound.elements_by_token.as_mut().unwrap().values_mut() {
            element.role = "AXPopUpButton".into();
        }
        CuaAppEngine::option_params(&mut inner, &context, &key, &args)
    };
    let fresh = params().await.unwrap();
    assert_eq!(fresh["identifier"], "save");
    assert_eq!(fresh["label"], "Save");
    // Anything may have moved: another row can now be where this one was.
    rig.click().await.expect("an ordinary click");
    let moved = params().await.unwrap_err();
    assert_eq!((moved.code(), moved.effect()), ("stale_reference", Effect::NotSent));
    rig.engine
        .call(context.clone(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let inner = rig.engine.inner.lock().await;
    assert!(!inner.bound[&key].frames_outdated, "a new read places everything again");
}

#[cfg(unix)]
#[tokio::test]
async fn a_menu_choice_follows_the_chat_send_rule() {
    let rig = FreezeRig::start(10, false).await;
    let context = startup_ctx_from(bound_ctx());
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    let bound = inner.bound.get_mut(&key).unwrap();
    bound.bundle_id = Some("com.tinyspeck.slackmacgap".into());
    bound.apply_input_guard_policy(Some(true));
    for element in bound.elements_by_token.as_mut().unwrap().values_mut() {
        element.role = "AXMenuButton".into();
    }
    let mut choose = |title: &str, matching: &str| {
        let args = json!({"elementRef": rig.button, "title": title, "match": matching});
        CuaAppEngine::option_params(&mut inner, &context, &key, &args).map_err(|e| e.code())
    };
    assert_eq!(choose("Send now", "exact").unwrap_err(), "permission_denied");
    assert_eq!(choose("Se", "prefix").unwrap_err(), "permission_denied");
    assert!(choose("Mute", "exact").is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn a_picture_after_a_person_used_the_window_places_nothing() {
    let rig = FreezeRig::start(10, false).await;
    let context = startup_ctx_from(bound_ctx());
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let picture = async || {
        rig.engine
            .call(context.clone(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");
        rig.engine.inner.lock().await.bound[&key].frames_outdated
    };
    assert!(!picture().await, "nobody touched the window");
    note_person(&rig.engine, super::super::input_log::InputKind::Pointer);
    assert!(picture().await, "the person may have scrolled it");
}

#[cfg(unix)]
#[tokio::test]
async fn a_drop_down_nothing_identifies_is_refused() {
    let rig = FreezeRig::start(10, false).await;
    let context = startup_ctx_from(bound_ctx());
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    let bound = inner.bound.get_mut(&key).unwrap();
    for element in bound.elements_by_token.as_mut().unwrap().values_mut() {
        element.role = "AXPopUpButton".into();
        element.identifier.clear();
        element.non_value_label.clear();
    }
    let args = json!({"elementRef": rig.button, "title": "Red"});
    let refused = CuaAppEngine::option_params(&mut inner, &context, &key, &args).unwrap_err();
    assert_eq!(refused.code(), "invalid_target");
}
