  // Shared scope of replace_field.js, joined in direct_cdp/scripts.rs after the field and naming helpers.
  function isSecretField(el) {
    frame = { doc: el.ownerDocument, win: el.ownerDocument.defaultView };
    var info = fieldInfo(el, frame.win.getComputedStyle(el));
    return Boolean(info && info.sensitive);
  }
