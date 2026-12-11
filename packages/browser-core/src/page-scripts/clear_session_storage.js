(function (origin) {
  try {
    if (location.origin !== origin) return false;
    sessionStorage.clear();
    return true;
  } catch (_) {
    return false;
  }
})
