(function (part) {
  // The parts of one upload wait here, in the isolated world: the page sees nothing before the last one.
  var KEY = "__goat2_upload_parts__";
  var held = globalThis[KEY];
  function end(answer) {
    if (held) clearTimeout(held.timer);
    delete globalThis[KEY];
    return answer;
  }

  if (part.seq === 0) {
    end();
    held = globalThis[KEY] = { id: part.uploadId, total: part.total, next: 0, files: [], input: this, connected: this.isConnected };
  }
  if (!held || held.id !== part.uploadId || held.total !== part.total || held.next !== part.seq || held.input !== this) {
    return end("out_of_order");
  }
  if (typeof part.fileName === "string") held.files.push({ name: part.fileName, type: part.mimeType || "", bytes: [] });
  var file = held.files[held.files.length - 1];
  if (!file) return end("out_of_order");
  // The page may have changed the input since the last part. One that never was in the page is a script's own.
  if (
    this.type !== "file" ||
    this.matches(":disabled") ||
    this.webkitdirectory ||
    (held.files.length > 1 && !this.multiple) ||
    (held.connected && !this.isConnected) ||
    !this.ownerDocument.defaultView
  ) {
    return end("field_mismatch");
  }

  var text = atob(part.chunkBase64);
  var bytes = new Uint8Array(text.length);
  for (var i = 0; i < text.length; i += 1) bytes[i] = text.charCodeAt(i);
  file.bytes.push(bytes);
  held.next += 1;
  clearTimeout(held.timer);
  if (held.next < held.total) {
    // A person who takes the tab over stops the upload, and then nobody can ask the page to forget it.
    held.timer = setTimeout(end, 30000);
    return "held";
  }

  var transfer = new DataTransfer();
  held.files.forEach(function (each) {
    transfer.items.add(new File(each.bytes, each.name, { type: each.type }));
  });
  end();
  this.files = transfer.files;
  this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  this.dispatchEvent(new Event("change", { bubbles: true }));
  return "attached";
})
