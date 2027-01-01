  // Shared scope of replace_field.js and paste_virtual.js, joined in direct_cdp/scripts.rs.
  var TEXT_TYPES = ["text", "search", "email", "url", "tel", "number"];
  var CODE_EDITORS = ".monaco-editor,.cm-editor,.ace_editor,.CodeMirror";
  function lookupId(id) {
    var reg = globalThis.__goat2_isolated_reg__;
    var ref = reg && reg.idToEl instanceof Map ? reg.idToEl.get(id) : null;
    return ref && typeof WeakRef === "function" && ref instanceof WeakRef ? ref.deref() : ref;
  }
  function isLive(el) { return Boolean(el && el.isConnected && el.ownerDocument.defaultView); }
  function isNative(el) { return el.tagName === "INPUT" || el.tagName === "TEXTAREA"; }
  // The field a click on the element types into: itself, the control of its label, or the editor around it.
  function fieldOf(el) {
    var label = typeof el.closest === "function" ? el.closest("label") : null;
    var at = !isNative(el) && !el.isContentEditable && label && label.control ? label.control : el;
    while (at.isContentEditable && at.parentElement && at.parentElement.isContentEditable) at = at.parentElement;
    return at;
  }
  function takesText(el) {
    return (el.tagName === "TEXTAREA" || TEXT_TYPES.indexOf(el.type) !== -1) && !el.matches(":disabled");
  }
  // The field of the target, or null. node is the element itself when the host resolved it (a closed shadow root's element
  // has no walker id).
  function targetField(args, node) {
    var target = node || lookupId(args.backendNodeId);
    if (target && target.nodeType === 3) target = target.parentElement;
    return isLive(target) ? fieldOf(target) : null;
  }
  function plain(text) { return String(text).normalize("NFC").replace(/\r\n?/g, "\n").replace(/\u00a0/g, " "); }
  // An editor ends its last line with a break of its own.
  function textOf(el) { return isNative(el) ? plain(el.value) : plain(el.innerText).replace(/\n$/, ""); }
  function wait(ms) { return new Promise(function(resolve) { setTimeout(resolve, ms); }); }
  // Every window of the page that this one may read: the focus can move from a frame to its page and back.
  function windowsAround(win) {
    var all = [];
    function isOpen(at) { try { return Boolean(at.document); } catch (_) { return false; } }
    function add(at) {
      if (!isOpen(at)) return;
      all.push(at);
      for (var i = 0; i < at.length; i += 1) add(at[i]);
    }
    while (win.parent !== win && isOpen(win.parent)) win = win.parent;
    add(win);
    return all;
  }
  // A page that is not painted draws no frame.
  function drawn() {
    return Promise.race([new Promise(function(resolve) { requestAnimationFrame(resolve); }), wait(100)]);
  }
  // Cancels the text the host is about to insert when isRight says no as it arrives: the page or a person may have moved
  // the focus or the selection since. What a person types meanwhile is not the insert and passes.
  function guardInsert(pin, el, wanted, isRight) {
    var windows = windowsAround(el.ownerDocument.defaultView);
    var guard = function(event) {
      var ours = wanted === "" ? /^delete/.test(event.inputType)
        : event.inputType === "insertText" && (typeof event.data !== "string" || plain(event.data) === wanted);
      if (!ours) return;
      // A frame without the focus still has an active element of its own, so the document has to be the same one.
      if (event.target && event.target.ownerDocument === el.ownerDocument && isRight()) { pin.letGo(); return; }
      pin.stopped = true;
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    pin.letGo = function() {
      windows.forEach(function(at) {
        // A frame that went to another site refuses this, and its listener went with its old document.
        try { at.removeEventListener("beforeinput", guard, true); } catch (_) {}
      });
    };
    windows.forEach(function(at) { at.addEventListener("beforeinput", guard, true); });
    // A delete by a person looks like the host's own, so that guard is a short one.
    setTimeout(pin.letGo, wanted === "" ? 1000 : 5000);
  }
