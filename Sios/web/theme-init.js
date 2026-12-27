// Resolve the saved appearance before CSS or the module graph can paint.
(() => {
  let mode = 'system';
  try {
    const saved = localStorage.getItem('sios-theme');
    if (saved === 'light' || saved === 'dark') mode = saved;
  } catch { /* Storage may be unavailable in a private window. */ }
  document.documentElement.dataset.theme = mode;
  const scheme = document.createElement('meta');
  scheme.name = 'color-scheme';
  scheme.content = mode === 'system' ? 'light dark' : mode;
  document.head.append(scheme);
})();
