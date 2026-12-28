import Sonner from './sonner.js';

(function () {
  'use strict';

  const endpoint = '/api/public/silema/interaction';
  const messageLimit = 60;
  const draftKey = 'silema-feed-draft';
  const themeKey = 'silema-theme';
  const unavailable = '服务暂时安静了！';
  const get = id => document.getElementById(id);
  const dialog = get('visitor-dialog');
  const open = get('open-visitor');
  const themeButton = get('silema-theme');
  const form = get('visitor-compose');
  const message = get('visitor-message');
  const count = get('visitor-count');
  const quota = get('visitor-quota');
  const quiet = get('visitor-unavailable');
  const challenge = get('visitor-challenge');
  const challengeLabel = get('visitor-challenge-label');
  const spoiler = get('visitor-spoiler');
  const choices = {
    poke: {
      panel: get('visitor-poke'),
      button: get('send-poke'),
      state: get('poke-status'),
      success: '你戳了一下服务',
      limited: '不要频繁戳啦！',
    },
    feed: {
      panel: get('visitor-feed'),
      button: get('open-feed'),
      state: get('feed-status'),
      success: '你投喂了服务！',
      limited: '不要频繁投喂啦！',
    },
  };
  let view;
  let loading = false;
  let pending;
  let sending = false;
  let interval;
  let widget;
  let turnstileLoading;
  let closing;
  let startedOnBackdrop = false;

  Sonner.init({ position: 'top-center', richColors: true });
  const toaster = get('sonner-toaster-list').parentElement;
  const themeMedia = matchMedia('(prefers-color-scheme: dark)');
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  let selectedTheme;

  try {
    selectedTheme = localStorage.getItem(themeKey);
    message.value = localStorage.getItem(draftKey) || '';
  } catch (_) {}
  if (message.value) {
    form.hidden = false;
    choices.feed.button.setAttribute('aria-expanded', 'true');
  }

  function applyTheme() {
    const dark = selectedTheme === 'dark' || (selectedTheme !== 'light' && themeMedia.matches);
    const theme = dark ? 'dark' : 'light';
    document.documentElement.dataset.theme = theme;
    document.querySelector('meta[name="theme-color"]').content = dark ? '#10141c' : '#f7f8fa';
    get('sonner-toaster-list').dataset.theme = theme;
    themeButton.textContent = dark ? '☀' : '☾';
    themeButton.setAttribute('aria-pressed', String(dark));
  }

  themeMedia.addEventListener('change', applyTheme);
  themeButton.addEventListener('click', () => {
    selectedTheme = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
    try { localStorage.setItem(themeKey, selectedTheme); } catch (_) {}
    applyTheme();
  });
  applyTheme();

  function retryText(seconds) {
    const minutes = Math.ceil(seconds / 60);
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    const duration = hours ? hours + ' 小时' + (rest ? ' ' + rest + ' 分钟' : '') : minutes + ' 分钟';
    return duration + '后再试喵！';
  }

  function messageSize() {
    return Array.from(message.value).length;
  }

  function secondsUntil(kind) {
    return view ? Math.max(0, Math.ceil((view[kind].retryAt - performance.now()) / 1000)) : 0;
  }

  function canSend(kind) {
    return view && view[kind].available && !view[kind].retryAt && !loading && !pending && !sending;
  }

  function quotaText() {
    const parts = [];
    for (const [kind, label, unit] of [['poke', '戳一戳', '次'], ['feed', '投喂', '条']]) {
      const value = view[kind].remaining;
      if (value >= 0) parts.push(label + ' ' + value + ' ' + unit);
    }
    return parts.length ? '全站剩余 · ' + parts.join(' · ') : '';
  }

  function render() {
    const left = messageLimit - messageSize();
    count.textContent = left < 0 ? '超出 ' + -left + ' 字' : '还可写 ' + left + ' 字';
    count.classList.toggle('is-over', left < 0);
    message.readOnly = !!pending || sending;
    get('send-feed').disabled = !canSend('feed') || !message.value.trim() || left < 0;
    const bothUnavailable = view && !view.poke.available && !view.feed.available;
    quiet.hidden = !bothUnavailable;
    for (const [kind, choice] of Object.entries(choices)) {
      choice.button.disabled = !canSend(kind);
      const seconds = secondsUntil(kind);
      const state = !view || bothUnavailable ? '' : !view[kind].available ? unavailable :
        seconds > 0 ? retryText(seconds) : view[kind].retryAt ? '正在更新…' : '';
      choice.state.textContent = state;
      choice.state.hidden = !state;
    }
    if (view) {
      const text = quotaText();
      quota.textContent = text;
      quota.hidden = !text;
    } else {
      quota.hidden = false;
    }
  }

  function dismissDialog() {
    if (closing) return closing;
    if (!dialog.open) return Promise.resolve();
    dialog.classList.remove('is-visible');
    stopChallenge();
    render();
    closing = new Promise(resolve => {
      setTimeout(() => {
        dialog.close();
        document.body.appendChild(toaster);
        closing = undefined;
        resolve();
      }, reducedMotion.matches ? 0 : 180);
    });
    return closing;
  }

  function onBackdrop(event) {
    if (event.target !== dialog) return false;
    const rect = dialog.getBoundingClientRect();
    return event.clientX < rect.left || event.clientX >= rect.right ||
      event.clientY < rect.top || event.clientY >= rect.bottom;
  }

  function applyView(payload) {
    const now = performance.now();
    for (const kind of Object.keys(choices)) {
      payload[kind].retryAt = payload[kind].retry_after > 0 ? now + payload[kind].retry_after * 1000 : 0;
    }
    view = payload;
  }

  async function loadQuota() {
    if (loading) return;
    loading = true;
    if (!view) quota.textContent = '正在读取额度…';
    render();
    try {
      const response = await fetch(endpoint, { cache: 'no-store', signal: AbortSignal.timeout(5000) });
      if (!response.ok) throw new Error('Unable to load quota');
      applyView(await response.json());
    } catch (_) {
      view = undefined;
      quota.textContent = '额度读取失败，正在重试…';
    } finally {
      loading = false;
      render();
    }
  }

  function stopChallenge() {
    if (widget !== undefined) window.turnstile.remove(widget);
    widget = undefined;
    challenge.hidden = true;
    pending = undefined;
  }

  function loadTurnstile() {
    if (window.turnstile) return Promise.resolve(window.turnstile);
    if (!turnstileLoading) {
      turnstileLoading = new Promise((resolve, reject) => {
        const script = document.createElement('script');
        const finish = ready => {
          clearTimeout(timeout);
          delete window.silemaTurnstileReady;
          if (ready) {
            resolve(window.turnstile);
          } else {
            script.remove();
            turnstileLoading = undefined;
            reject(new Error('Unable to load verification'));
          }
        };
        const timeout = setTimeout(() => finish(false), 12000);
        window.silemaTurnstileReady = () => finish(true);
        script.src = 'https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit&onload=silemaTurnstileReady';
        script.async = true;
        script.onerror = () => finish(false);
        document.head.appendChild(script);
      });
    }
    return turnstileLoading;
  }

  async function start(kind) {
    if (!canSend(kind)) return;
    const action = { kind, message: kind === 'feed' ? message.value.trim() : '' };
    const siteKey = view.site_key;
    pending = action;
    choices[kind].panel.appendChild(challenge);
    challenge.hidden = false;
    challengeLabel.textContent = '正在加载人机校验…';
    render();

    function verificationFailed() {
      if (pending !== action) return;
      stopChallenge();
      render();
      Sonner.error('人机校验未完成，请重试。');
    }

    try {
      const turnstile = await loadTurnstile();
      if (pending !== action || !dialog.open) return;
      challengeLabel.textContent = '请完成人机校验';
      widget = turnstile.render(get('visitor-widget'), {
        sitekey: siteKey,
        action: 'silema_' + kind,
        size: challenge.parentElement.clientWidth < 320 ? 'compact' : 'normal',
        theme: document.documentElement.dataset.theme,
        'response-field': false,
        retry: 'never',
        callback: token => {
          if (pending === action) submit(action, token);
        },
        'error-callback': verificationFailed,
        'expired-callback': verificationFailed,
        'timeout-callback': verificationFailed,
      });
    } catch (_) {
      verificationFailed();
    }
  }

  async function submit(action, token) {
    stopChallenge();
    sending = true;
    render();
    const choice = choices[action.kind];
    try {
      const response = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...action, token }),
        signal: AbortSignal.timeout(15000),
      });
      const payload = await response.json();
      if (payload.poke && payload.feed && response.status < 500) applyView(payload);
      if (response.status === 202 && (payload.code === 'sent' || payload.code === 'queued')) {
        if (action.kind === 'feed') {
          message.value = '';
          try { localStorage.removeItem(draftKey); } catch (_) {}
          form.hidden = true;
          choices.feed.button.setAttribute('aria-expanded', 'false');
        }
        await dismissDialog();
        Sonner.success(payload.code === 'queued' ? '已加入离线队列，服务恢复后就会收到' : choice.success);
      } else if (response.status === 429) {
        const seconds = Number(response.headers.get('Retry-After'));
        if (view && seconds > 0) {
          view[action.kind].retryAt = Math.max(view[action.kind].retryAt, performance.now() + seconds * 1000);
        }
        Sonner.warning(choice.limited + (seconds > 0 ? ' ' + retryText(seconds) : ''));
      } else if (payload.code === 'verification_failed') {
        Sonner.error('人机校验未完成，请重试。');
      } else if (payload.code === 'unavailable') {
        Sonner.warning(unavailable);
      } else if (payload.code === 'delivery_uncertain') {
        Sonner.error('暂时无法确认是否送出。');
        if (dialog.open) loadQuota();
      } else {
        Sonner.error('暂时无法发送，请稍后再试。');
      }
    } catch (_) {
      Sonner.error('暂时无法确认是否送出。');
      if (dialog.open) loadQuota();
    } finally {
      sending = false;
      render();
    }
  }

  open.addEventListener('click', () => {
    if (dialog.open) return;
    startedOnBackdrop = false;
    dialog.showModal();
    dialog.appendChild(toaster);
    requestAnimationFrame(() => {
      if (!dialog.open || closing) return;
      dialog.getBoundingClientRect();
      dialog.classList.add('is-visible');
    });
    spoiler.setAttribute('aria-pressed', 'false');
    loadQuota();
    interval = setInterval(() => {
      if (sending || pending || loading) return;
      if (!view || Object.keys(choices).some(kind => view[kind].retryAt && !secondsUntil(kind))) loadQuota();
      render();
    }, 5000);
  });
  get('close-visitor').addEventListener('click', dismissDialog);
  dialog.addEventListener('cancel', event => {
    event.preventDefault();
    dismissDialog();
  });
  dialog.addEventListener('pointerdown', event => {
    startedOnBackdrop = onBackdrop(event);
  });
  dialog.addEventListener('click', event => {
    if (startedOnBackdrop && onBackdrop(event)) dismissDialog();
    startedOnBackdrop = false;
  });
  dialog.addEventListener('close', () => {
    if (dialog.open) return;
    clearInterval(interval);
    stopChallenge();
    document.body.appendChild(toaster);
    render();
  });
  choices.poke.button.addEventListener('click', () => start('poke'));
  choices.feed.button.addEventListener('click', () => {
    form.hidden = !form.hidden;
    choices.feed.button.setAttribute('aria-expanded', String(!form.hidden));
    if (!form.hidden) message.focus();
  });
  message.addEventListener('input', () => {
    try { localStorage.setItem(draftKey, message.value); } catch (_) {}
    render();
  });
  form.addEventListener('submit', event => {
    event.preventDefault();
    if (message.value.trim() && messageSize() <= messageLimit) start('feed');
  });
  spoiler.addEventListener('click', () => {
    spoiler.setAttribute('aria-pressed', String(spoiler.getAttribute('aria-pressed') === 'false'));
  });
  render();
})();
