(function () {
  'use strict';

  var STATUS = {
    operational: { label: '正常', tone: 'green', icon: '✓' },
    maintenance: { label: '睡眠', tone: 'blue', icon: '☾' },
    high_load: { label: '高负载', tone: 'amber', icon: '!' },
    idle: { label: '待机', tone: 'green', icon: '·' },
    degraded: { label: '降级', tone: 'amber', icon: '!' },
    disconnected: { label: '失联', tone: 'gray', icon: '×' },
    no_telemetry: { label: '无遥测', tone: 'gray', icon: '×' },
    offline: { label: '离线', tone: 'gray', icon: '×' },
    outage: { label: '中断', tone: 'red', icon: '!' },
    major_outage: { label: '中断', tone: 'red', icon: '!' },
    monitoring: { label: '观察中', tone: 'amber', icon: '!' },
    unknown: { label: '无数据', tone: 'gray', icon: '?' },
    private: { label: '已隐身', tone: 'gray', icon: '—' }
  };

  var OVERALL = {
    operational: { title: 'All Systems Operational', sub: 'Everything is up and running' },
    maintenance: { title: 'Scheduled Maintenance', sub: 'Sleep mode is active — consciousness offline' },
    monitoring: { title: 'Monitoring', sub: 'Some signals are being watched' },
    major_outage: { title: 'Major Outage', sub: 'No vital signs signal right now' },
    private: { title: 'Private Mode', sub: 'This page is hidden for now' }
  };

  var COMPONENT_NAME_ZH = {
    core_vitality: '核心服务',
    consciousness: '清醒状态',
    cardiac_pump: '心率监测',
    sleep_recovery: '睡眠质量',
    kairo_telemetry: '手表上下行链路'
  };

  function componentDetail(component) {
    if (!component || !component.detail) return '';
    if (component.id === 'cardiac_pump') {
      return component.detail.replace(/~?\s*(\d+)\s*bpm/i, '约 $1 次/分');
    }
    return component.detail;
  }

  var INCIDENT_TITLE_ZH = {
    'Scheduled Maintenance': '计划维护',
    'Disconnected': '链路失联',
    'High Load': '高负载'
  };

  var KIND_TONE = {
    maintenance: 'blue',
    sleep_enter: 'blue',
    wake: 'green',
    high_load: 'amber',
    degraded: 'amber',
    outage: 'red',
    disconnected: 'gray',
    reconnected: 'green',
    unresponsive: 'red',
    info: 'blue'
  };

  var BAR_TONE = {
    operational: 'green',
    degraded: 'amber',
    maintenance: 'blue',
    high_load: 'amber',
    idle: 'green',
    disconnected: 'gray',
    no_telemetry: 'gray',
    offline: 'gray',
    outage: 'red',
    major_outage: 'red',
    monitoring: 'amber',
    unknown: 'graylight',
    private: 'graylight'
  };

  var TIME_FMT = new Intl.DateTimeFormat('zh-CN', {
    timeZone: 'Asia/Shanghai', hour: '2-digit', minute: '2-digit', hour12: false
  });

  var coreBars = document.getElementById('core-bars');
  var sleepBars = document.getElementById('sleep-bars');
  var componentsEl = document.getElementById('components');
  var incidentsEl = document.getElementById('incidents');
  var ongoingSection = document.getElementById('ongoing-section');
  var ongoingEl = document.getElementById('ongoing');
  var tooltip = document.getElementById('tooltip');
  var refreshBtn = document.getElementById('refresh');

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = text;
    return node;
  }

  function statusInfo(key) {
    return STATUS[key] || { label: key || 'Unknown', tone: 'gray', icon: '?' };
  }

  function toneFor(status) {
    return BAR_TONE[status] || 'graylight';
  }

  function pill(status, label) {
    var info = statusInfo(status);
    var span = el('span', 'status-pill tone-' + info.tone);
    span.textContent = label || info.label;
    return span;
  }

  function formatPct(value) {
    return Number(value).toFixed(1).replace(/\.0$/, '');
  }

  function setText(id, text) {
    var node = document.getElementById(id);
    if (node) node.textContent = text;
  }

  function formatClock(ts) {
    try { return TIME_FMT.format(new Date(ts)); } catch (e) { return '--:--'; }
  }

  function formatDay(day) {
    if (!day) return '';
    var parts = day.split('-');
    if (parts.length !== 3) return day;
    return Number(parts[1]) + ' 月 ' + Number(parts[2]) + ' 日';
  }

  function formatLongDay(day) {
    if (!day) return '';
    var parts = day.split('-');
    if (parts.length !== 3) return day;
    return parts[0] + ' 年 ' + Number(parts[1]) + ' 月 ' + Number(parts[2]) + ' 日';
  }

  function formatDateTs(ts) {
    try { return formatLongDay(new Date(ts + 8 * 3600 * 1000).toISOString().slice(0, 10)); } catch (e) { return ''; }
  }

  function showTooltip(target, tip) {
    tooltip.textContent = '';
    tooltip.className = 'tooltip';
    tooltip.appendChild(el('div', 'tooltip-head tone-' + (tip.tone || 'gray'), tip.label || '状态'));
    var body = el('div', 'tooltip-body');
    body.appendChild(el('div', 'tooltip-date', tip.date || ''));
    if (tip.title) {
      var card = el('div', 'tooltip-card');
      card.appendChild(el('div', 'tooltip-card-text', tip.title));
      body.appendChild(card);
    }
    if (tip.detail) body.appendChild(el('div', 'tooltip-detail', tip.detail));
    tooltip.appendChild(body);
    var arrow = el('span', 'tooltip-arrow');
    tooltip.appendChild(arrow);
    tooltip.hidden = false;

    var rect = target.getBoundingClientRect();
    var tipRect = tooltip.getBoundingClientRect();
    var left = rect.left + rect.width / 2 - tipRect.width / 2;
    if (left < 8) left = 8;
    if (left + tipRect.width > window.innerWidth - 8) left = window.innerWidth - tipRect.width - 8;
    var top = rect.top - tipRect.height - 12;
    var arrowTop = false;
    if (top < 8) { top = rect.bottom + 12; arrowTop = true; }
    if (arrowTop) tooltip.classList.add('arrow-top');
    tooltip.style.left = left + 'px';
    tooltip.style.top = top + 'px';
    var arrowLeft = rect.left + rect.width / 2 - left;
    arrowLeft = Math.max(14, Math.min(tipRect.width - 14, arrowLeft));
    arrow.style.left = (arrowLeft - 5) + 'px';
  }

  function hideTooltip() { tooltip.hidden = true; }

  function attachTip(node, tip) {
    var aria = [tip.date, tip.label, tip.title, tip.detail].filter(Boolean).join(' · ');
    node.dataset.tip = aria;
    node.setAttribute('aria-label', aria);
    node.addEventListener('mouseenter', function () { showTooltip(node, tip); });
    node.addEventListener('mouseleave', hideTooltip);
    node.addEventListener('focus', function () { showTooltip(node, tip); });
    node.addEventListener('blur', hideTooltip);
  }

  function renderHero(page) {
    var overall = page.overall || (page.private ? 'private' : 'unknown');
    var info = OVERALL[overall] || OVERALL.major_outage;
    var tone = (STATUS[overall] || STATUS.unknown).tone;
    var hero = document.getElementById('hero');
    hero.className = 'hero tone-' + tone;
    setText('hero-title', info.title);
    setText('hero-sub', info.sub);
    document.title = info.title + ' · 似了吗';
  }

  function renderCoreBars(days) {
    coreBars.textContent = '';
    if (!Array.isArray(days) || !days.length) {
      var empty = el('div', 'empty-state', '暂无可用性历史');
      empty.style.gridColumn = '1 / -1';
      coreBars.appendChild(empty);
      return;
    }
    var firstRecorded = -1;
    days.forEach(function (day, index) {
      if (firstRecorded !== -1) return;
      if (day.status !== 'unknown' || (day.sleep_grade && day.sleep_grade !== 'unknown')) firstRecorded = index;
    });
    if (firstRecorded === -1) firstRecorded = days.length;
    days.forEach(function (day, index) {
      var unrecorded = index < firstRecorded;
      var bar = el('button', 'bar tone-' + (unrecorded ? 'unrecorded' : toneFor(day.status)));
      bar.type = 'button';
      bar.setAttribute('role', 'listitem');
      var info = statusInfo(day.status);
      var tip;
      if (unrecorded) {
        tip = { tone: 'gray', label: '无记录', date: formatLongDay(day.day), title: '尚未开始记录' };
      } else {
        var title = '全天在线';
        if (day.status === 'unknown') title = '当天没有收到数据';
        else if (day.status === 'degraded') title = '核心服务降级';
        else if (day.status === 'high_load') title = '核心服务高负载';
        else if (day.status !== 'operational') title = info.label;
        var details = [];
        if (day.uptime_pct !== null && day.uptime_pct !== undefined) details.push('在线率 ' + formatPct(day.uptime_pct) + '%');
        if (day.sleep_score !== null && day.sleep_score !== undefined) {
          details.push('睡眠评分 ' + Math.round(Number(day.sleep_score)) + ' 分');
        }
        tip = { tone: info.tone, label: info.label, date: formatLongDay(day.day), title: title, detail: details.filter(Boolean).join(' · ') };
      }
      attachTip(bar, tip);
      coreBars.appendChild(bar);
    });
  }

  function renderSleepBars(slots, meta) {
    sleepBars.textContent = '';
    if (!Array.isArray(slots) || !slots.length) {
      var empty = el('div', 'empty-state', '暂无 24 小时趋势');
      empty.style.gridColumn = '1 / -1';
      sleepBars.appendChild(empty);
      return;
    }
    var settleMin = Number(meta && meta.slot_settle_minutes) || 5;
    slots.forEach(function (slot) {
      var phase = slot.phase || 'final';
      var provisional = phase === 'current' || phase === 'settling';
      var bar = el('button', 'bar tone-' + toneFor(slot.status) + (provisional ? ' phase-' + phase : ''));
      bar.type = 'button';
      bar.setAttribute('role', 'listitem');
      if (provisional) bar.dataset.phase = phase;
      var start = Number(slot.start);
      var end = start + 30 * 60 * 1000;
      var info = statusInfo(slot.status);
      var details = [];
      if (slot.bpm) details.push('心率约 ' + slot.bpm + ' 次/分');
      if (slot.sleep_state === 'sleeping') details.push('睡眠');
      else if (slot.sleep_state === 'awake') details.push('清醒');
      if (phase === 'current') details.push('当前时段 · 实时更新中');
      else if (phase === 'settling') details.push('刚结束 · 结算中（' + settleMin + ' 分钟后定稿）');
      var tip = {
        tone: info.tone,
        label: info.label,
        date: formatDateTs(start),
        title: formatClock(start) + '–' + formatClock(end),
        detail: details.join(' · ')
      };
      attachTip(bar, tip);
      sleepBars.appendChild(bar);
    });
  }

  function renderComponents(page) {
    componentsEl.textContent = '';
    var comps = Array.isArray(page.components) ? page.components : [];
    var core = null;
    var rest = [];
    comps.forEach(function (c) {
      if (c.id === 'core_vitality') core = c;
      else rest.push(c);
    });

    var corePill = document.getElementById('core-pill');
    if (core) {
      var coreInfo = statusInfo(core.status);
      corePill.className = 'status-pill tone-' + coreInfo.tone;
      corePill.textContent = coreInfo.label;
    } else {
      corePill.className = 'status-pill tone-gray';
      corePill.textContent = '等待数据';
    }
    var slate = rest.find(function (c) { return c.id === 'cardiac_pump'; });
    var slotPill = document.getElementById('slots-pill');
    if (slate) {
      var slateInfo = statusInfo(slate.status);
      slotPill.className = 'status-pill tone-' + slateInfo.tone;
      slotPill.textContent = slateInfo.label;
    } else {
      slotPill.className = 'status-pill tone-gray';
      slotPill.textContent = '等待数据';
    }

    if (!rest.length) {
      componentsEl.appendChild(el('div', 'empty-state', '没有可显示的组件状态'));
      return;
    }
    rest.forEach(function (c) {
      var row = el('div', 'component-row');
      var main = el('div', 'component-main');
      main.appendChild(el('div', 'component-name', COMPONENT_NAME_ZH[c.id] || c.label || c.id));
      var detail = componentDetail(c);
      if (detail) main.appendChild(el('div', 'component-detail', detail));
      row.appendChild(main);
      var label = null;
      if (c.id === 'consciousness') {
        if (c.status === 'operational') label = '清醒中';
        else if (c.status === 'maintenance') label = '睡眠中';
      }
      row.appendChild(pill(c.status, label));
      componentsEl.appendChild(row);
    });
  }

  function appendIncidentBody(card, incident) {
    if (!Array.isArray(incident.timeline) || !incident.timeline.length) {
      if (incident.summary) card.appendChild(el('p', 'incident-summary', incident.summary));
      return;
    }

    var dates = new Intl.DateTimeFormat('zh-CN', {
      timeZone: 'Asia/Shanghai', month: 'numeric', day: 'numeric'
    });
    var timelineItems = incident.timeline;
    if (incident.source === 'manual' && incident.summary) {
      timelineItems = [{ at: incident.started_at, title: incident.title, text: incident.summary }].concat(incident.timeline);
    }
    var firstDay = dates.format(timelineItems[0].at);
    var crossesMidnight = timelineItems.some(function (update) {
      return dates.format(update.at) !== firstDay;
    });
    var timeline = el('ol', 'incident-timeline');
    var previousTime;
    timelineItems.forEach(function (update, index) {
      var row = el('li', 'incident-update');
      if (update.at !== previousTime) {
        var clock = formatClock(update.at);
        var label = crossesMidnight ? dates.format(update.at) + ' ' + clock : clock;
        var time = el('time', 'incident-update-time', label);
        time.dateTime = new Date(update.at).toISOString();
        row.appendChild(time);
      }
      if (update.title && (index > 0 || update.title !== incident.title)) {
        row.appendChild(el('strong', 'incident-update-title', update.title));
      }
      if (update.text) row.appendChild(el('div', '', update.text));
      timeline.appendChild(row);
      previousTime = update.at;
    });
    card.appendChild(timeline);
  }

  function renderOngoing(page) {
    if (!ongoingSection || !ongoingEl) return;
    var items = (Array.isArray(page.incidents) ? page.incidents : []).filter(function (it) {
      return it && (it.ongoing || !it.resolved_at);
    });
    ongoingEl.textContent = '';
    if (!items.length) {
      ongoingSection.hidden = true;
      return;
    }
    ongoingSection.hidden = false;
    items.forEach(function (it) {
      var card = el('div', 'incident-item ongoing-item');
      var head = el('div', 'incident-head');
      var tone = KIND_TONE[it.kind] || 'green';
      head.appendChild(el('span', 'incident-dot tone-' + tone));
      head.appendChild(el('span', 'incident-title', INCIDENT_TITLE_ZH[it.title] || it.title || '事件'));
      var status = it.kind === 'unresponsive' ? '长期无响应' : '进行中';
      head.appendChild(el('span', 'incident-state', status));
      if (!it.timeline || !it.timeline.length) {
        head.appendChild(el('span', 'incident-time', '开始于 ' + (it.started_hour || '--:--')));
      }
      card.appendChild(head);
      appendIncidentBody(card, it);
      ongoingEl.appendChild(card);
    });
  }

  function renderIncidents(page) {
    incidentsEl.textContent = '';
    var items = (Array.isArray(page.incidents) ? page.incidents : []).filter(function (it) {
      return it && !it.ongoing && it.resolved_at;
    });
    if (!items.length) {
      incidentsEl.appendChild(el('div', 'empty-state', '近期没有需要播报的事件'));
      return;
    }
    var groups = {};
    var order = [];
    items.forEach(function (it) {
      var key = it.day || '更早';
      if (!groups[key]) { groups[key] = []; order.push(key); }
      groups[key].push(it);
    });
    var meta = page.meta || {};
    order.forEach(function (key) {
      var day = el('div', 'incident-day');
      var heading = key;
      if (key === meta.today) heading = '今天';
      else if (key === meta.yesterday) heading = '昨天';
      else heading = formatDay(key) || key;
      day.appendChild(el('h3', '', heading));
      groups[key].forEach(function (it) {
        var item = el('article', 'incident-item');
        if (it.id) item.id = 'incident-' + it.id;
        var head = el('div', 'incident-head');
        var tone = it.kind === 'high_load' && !it.ongoing ? 'green' : (KIND_TONE[it.kind] || 'green');
        head.appendChild(el('span', 'incident-dot tone-' + tone));
        head.appendChild(el('span', 'incident-title', INCIDENT_TITLE_ZH[it.title] || it.title || '事件'));
        if (it.timeline && it.timeline.length) {
          head.appendChild(el('span', 'incident-state', '已结束'));
        } else {
          var timeText = it.started_hour || '--:--';
          if (it.resolved_hour && it.resolved_hour !== timeText) timeText += ' — ' + it.resolved_hour;
          head.appendChild(el('span', 'incident-time', timeText));
        }
        item.appendChild(head);
        appendIncidentBody(item, it);
        day.appendChild(item);
      });
      incidentsEl.appendChild(day);
    });
  }

  function render(page) {
    if (!page || typeof page !== 'object') return;
    renderHero(page);
    var meta = page.meta || {};
    setText('updated-at', meta.generated_at ? '更新于 ' + formatClock(meta.generated_at) : '—');

    if (page.private) {
      renderCoreBars([]);
      renderSleepBars([], meta);
      renderComponents(page);
      renderOngoing(page);
      renderIncidents(page);
      return;
    }
    renderCoreBars(page.core_history);
    renderSleepBars(page.cardiac_sleep, meta);
    renderComponents(page);
    renderOngoing(page);
    renderIncidents(page);
  }

  function loadStatus() {
    return fetch('/api/public/status', { cache: 'no-store' })
      .then(function (response) { if (!response.ok) throw new Error('status ' + response.status); return response.json(); })
      .then(render);
  }

  function connect() {
    if (!window.EventSource) return;
    var source = new EventSource('/api/public/status/stream');
    source.addEventListener('status', function (event) {
      try { render(JSON.parse(event.data)); } catch (e) { /* ignore malformed frame */ }
    });
  }

  window.addEventListener('scroll', hideTooltip, { passive: true });
  window.addEventListener('resize', hideTooltip);

  if (refreshBtn) {
    refreshBtn.addEventListener('click', function () {
      refreshBtn.disabled = true;
      refreshBtn.textContent = '刷新中…';
      loadStatus().catch(function () {}).finally(function () {
        refreshBtn.disabled = false;
        refreshBtn.textContent = '刷新';
      });
    });
  }

  loadStatus().catch(function () {}).finally(function () { connect(); });
})();
