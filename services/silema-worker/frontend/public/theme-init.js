(function () {
    var theme;
    try { theme = localStorage.getItem('silema-theme'); } catch (_) {}
    if (theme !== 'light' && theme !== 'dark') theme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
    document.documentElement.dataset.theme = theme;
    document.querySelector('meta[name="theme-color"]').content = theme === 'dark' ? '#10141c' : '#f7f8fa';
  })();
