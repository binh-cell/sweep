(() => {
  const tauri = window.__TAURI__;
  const invoke = tauri.core.invoke;

  const ICONS = {
    folderOpen: '<path d="M3.5 8V6.8a2 2 0 0 1 2-2h3.8l2 2.2H18a2 2 0 0 1 2 2V10"/><path d="M3.7 10h17.6l-1.8 7.2a2 2 0 0 1-1.9 1.5H5.6a2 2 0 0 1-1.9-1.5z"/>',
    check: '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
    minus: '<path d="M6 12h12"/>',
    warning: '<path d="M12 4 3 20h18z"/><path d="M12 9.5v4.5M12 17.2v.1"/>',
  };

  // One line per category, so people can judge what is safe to keep.
  const CATEGORY_HINTS = {
    Application: 'The app itself',
    'Application Support': 'App data, can include your own content',
    Caches: 'Temporary files, cookies and website data',
    Containers: 'Sandboxed app data, can include documents',
    Preferences: 'Settings',
    'Saved State': 'Window positions',
    Logs: 'Activity and crash logs',
    'Launch Agents': 'Background helpers',
    Other: 'Anything else matched by name or ID',
  };

  const state = {
    apps: [],
    appsLoading: true,
    appsError: null,
    query: '',
    selectedPath: null,
    scanning: false,
    scanToken: 0,
    result: null,
    selected: new Set(),
    permanent: false,
    modal: null,
    removing: false,
    dragOver: false,
  };

  let toastTimer = null;
  let picking = false;

  const $ = (id) => document.getElementById(id);

  function icon(name, size = 16) {
    return `<svg class="icon" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${size <= 12 ? 3 : 1.8}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name] || ''}</svg>`;
  }

  function esc(value) {
    return String(value ?? '').replace(/[&<>"']/g, (char) => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      '"': '&quot;',
      "'": '&#39;',
    }[char]));
  }

  function errText(error) {
    if (typeof error === 'string') return error;
    if (error && typeof error.message === 'string') return error.message;
    return String(error);
  }

  function formatBytes(bytes) {
    const value = Number(bytes) || 0;
    if (value < 1024) return `${value} B`;
    const units = ['KB', 'MB', 'GB', 'TB'];
    let size = value;
    let index = -1;
    do {
      size /= 1024;
      index += 1;
    } while (size >= 1024 && index < units.length - 1);
    const digits = size >= 100 ? 0 : 1;
    return `${size.toFixed(digits)} ${units[index]}`;
  }

  function baseName(path) {
    const trimmed = String(path || '').replace(/\/+$/, '');
    const index = trimmed.lastIndexOf('/');
    return index >= 0 ? trimmed.slice(index + 1) : trimmed;
  }

  function prettyPath(path) {
    const value = String(path || '');
    const match = value.match(/^\/Users\/[^/]+/);
    return match ? `~${value.slice(match[0].length)}` : value;
  }

  function parentLabel(path) {
    const trimmed = String(path || '').replace(/\/+$/, '');
    const index = trimmed.lastIndexOf('/');
    if (index <= 0) return prettyPath(trimmed);
    return prettyPath(trimmed.slice(0, index));
  }

  function plural(count, noun) {
    return `${count} ${noun}${count === 1 ? '' : 's'}`;
  }

  function isAppBundle(path) {
    return path.toLowerCase().endsWith('.app');
  }

  function iconSrc(path) {
    if (!path) return null;
    try {
      return tauri.core.convertFileSrc(path);
    } catch (_) {
      return null;
    }
  }

  // WebKit can't draw .icns files in an <img>, but they hold ordinary PNGs.
  // Pull out the one closest to what we display.
  const ICNS_PREFERENCE = ['ic13', 'ic08', 'ic07', 'ic14', 'ic09', 'ic12', 'icp6', 'ic10', 'ic11', 'icp5'];

  function pngFromIcns(buffer) {
    const view = new DataView(buffer);
    const tag = (offset) => String.fromCharCode(...new Uint8Array(buffer, offset, 4));
    if (buffer.byteLength < 16 || tag(0) !== 'icns') return null;
    const images = new Map();
    let offset = 8;
    while (offset + 12 <= buffer.byteLength) {
      const length = view.getUint32(offset + 4);
      if (length < 8 || offset + length > buffer.byteLength) break;
      if (view.getUint32(offset + 8) === 0x89504e47) {
        images.set(tag(offset), new Uint8Array(buffer, offset + 8, length - 8));
      }
      offset += length;
    }
    const type = ICNS_PREFERENCE.find((name) => images.has(name));
    return type ? new Blob([images.get(type)], { type: 'image/png' }) : null;
  }

  const iconUrls = new Map(); // icon path -> image URL, or null when unreadable
  const iconLoads = new Map();

  function loadIcon(path) {
    if (!iconLoads.has(path)) {
      iconLoads.set(path, (async () => {
        let url = null;
        try {
          const src = iconSrc(path);
          if (!/\.icns$/i.test(path)) {
            url = src;
          } else {
            const response = await fetch(src);
            const png = response.ok ? pngFromIcns(await response.arrayBuffer()) : null;
            if (png) url = URL.createObjectURL(png);
          }
        } catch (_) {
          // Keep the letter tile.
        }
        iconUrls.set(path, url);
        return url;
      })());
    }
    return iconLoads.get(path);
  }

  function hydrateIcons(root) {
    root.querySelectorAll('[data-icon]').forEach(async (element) => {
      const url = await loadIcon(element.dataset.icon);
      if (!url || element.classList.contains('has-image')) return;
      const image = new Image();
      image.alt = '';
      image.onload = () => {
        element.classList.add('has-image');
        element.append(image);
      };
      image.src = url;
    });
  }

  function appIcon(app, size) {
    const name = app && app.name ? app.name : 'App';
    const path = app && app.iconPath;
    const url = path && iconUrls.get(path);
    if (url) {
      return `<span class="app-icon has-image" style="--size:${size}px"><img src="${esc(url)}" alt="" /></span>`;
    }
    const letter = (name.trim()[0] || '?').toUpperCase();
    return `<span class="app-icon" style="--size:${size}px" ${path ? `data-icon="${esc(path)}"` : ''}><span class="app-icon-fallback">${esc(letter)}</span></span>`;
  }

  function selectedApp() {
    if (state.result) return state.result.app;
    return state.apps.find((app) => app.path === state.selectedPath) || null;
  }

  function selectedFiles() {
    if (!state.result) return [];
    return state.result.files.filter((file) => state.selected.has(file.path));
  }

  function selectedBytes() {
    return selectedFiles().reduce((sum, file) => sum + (Number(file.sizeBytes) || 0), 0);
  }

  function showToast(message, kind = 'info') {
    const element = $('toast');
    element.textContent = message;
    element.className = `toast show ${kind === 'error' ? 'error' : ''}`;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      element.classList.remove('show');
    }, 3800);
  }

  function showSkeleton() {
    return Array.from({ length: 10 }, () => '<div class="skeleton-row"><i></i><b></b></div>').join('');
  }

  function appRowHtml(app) {
    const selected = state.selectedPath === app.path;
    return `<button class="app-row" type="button" data-path="${esc(app.path)}" ${selected ? 'aria-current="true"' : ''} title="${esc(app.path)}">
      ${appIcon(app, 32)}
      <span class="app-row-text">
        <span class="app-row-name">${esc(app.name)}</span>
        ${app.version ? `<span class="app-row-sub">${esc(app.version)}</span>` : ''}
      </span>
    </button>`;
  }

  function renderSidebar() {
    const list = $('app-list');
    $('search').placeholder = state.appsLoading || state.appsError
      ? 'Search apps'
      : `Search ${plural(state.apps.length, 'app')}`;

    if (state.appsLoading) {
      list.innerHTML = showSkeleton();
      return;
    }
    if (state.appsError) {
      list.innerHTML = `<div class="list-empty"><strong>Couldn't read Applications</strong>${esc(state.appsError)}<button type="button" data-action="retry-apps">Try again</button></div>`;
      return;
    }
    const query = state.query.trim().toLowerCase();
    const filtered = state.apps.filter((app) => {
      if (!query) return true;
      return `${app.name} ${app.bundleId || ''} ${app.path}`.toLowerCase().includes(query);
    });
    if (filtered.length === 0) {
      list.innerHTML = `<div class="list-empty"><strong>No apps found</strong>Nothing matches “${esc(state.query.trim())}”.</div>`;
      return;
    }
    // Rebuilding the list drops keyboard focus, so put it back on the same app.
    const focused = list.contains(document.activeElement) ? document.activeElement.dataset.path : null;
    list.innerHTML = filtered.map(appRowHtml).join('');
    hydrateIcons(list);
    if (focused) {
      const row = [...list.children].find((element) => element.dataset.path === focused);
      if (row) row.focus({ preventScroll: true });
    }
  }

  function emptyView() {
    return `<div class="empty-state">
      <img class="broom" src="broom.png" alt="" width="200" height="196" />
      <h1>Drop an app here to uninstall it</h1>
      <p>Or pick one from the list. Sweep finds its caches, settings and leftover files, and you choose what goes.</p>
      <button class="btn primary large" type="button" data-action="pick">Choose app…</button>
    </div>`;
  }

  function detailHeadHtml(app, reveal) {
    const meta = [
      app.version ? `<span>Version ${esc(app.version)}</span>` : '',
      app.bundleId ? `<span class="selectable" title="${esc(app.bundleId)}">${esc(app.bundleId)}</span>` : '',
    ].join('');
    return `<header class="detail-head">
      ${appIcon(app, 64)}
      <div class="detail-title">
        <h1 title="${esc(app.path)}">${esc(app.name)}</h1>
        <div class="detail-meta">${meta}</div>
      </div>
      ${reveal ? `<button class="btn" type="button" data-reveal="${esc(app.path)}">${icon('folderOpen', 15)}<span>Reveal in Finder</span></button>` : ''}
    </header>`;
  }

  function scanningView() {
    const app = selectedApp() || { name: baseName(state.selectedPath || '').replace(/\.app$/i, '') || 'App' };
    return `<div class="detail-view">
      ${detailHeadHtml(app, false)}
      <section class="space-map" role="status">
        <div class="map-head"><strong>Scanning…</strong><span>Looking for files that belong to ${esc(app.name)}</span></div>
        <div class="map-scan"></div>
      </section>
    </div>`;
  }

  function fileRowHtml(file, index, checked) {
    const name = baseName(file.path);
    return `<div class="file-row ${checked ? '' : 'unchecked'}" data-index="${index}">
      <label class="check-hit">
        <input class="check" type="checkbox" data-index="${index}" aria-label="${esc(name)}, ${formatBytes(file.sizeBytes)}${file.review ? `, ${esc(file.review)}` : ''}" ${checked ? 'checked' : ''} />
        <span class="check-ui">${icon('check', 12)}</span>
      </label>
      <div class="file-info" title="${file.review ? `${esc(file.review)}
` : ''}${esc(file.path)}">
        <span class="file-name">${esc(name)}</span>
        <span class="file-path">${file.review ? `<b class="file-review">${esc(file.review)}</b> · ` : ''}${esc(parentLabel(file.path))}</span>
      </div>
      <button class="icon-btn row-reveal" type="button" data-reveal="${esc(file.path)}" title="Reveal in Finder" aria-label="Reveal ${esc(name)} in Finder">${icon('folderOpen', 15)}</button>
      <span class="file-size">${formatBytes(file.sizeBytes)}</span>
    </div>`;
  }

  function groupFiles(files) {
    const groups = new Map();
    files.forEach((file, index) => {
      if (!groups.has(file.category)) {
        groups.set(file.category, { category: file.category, rows: [], bytes: 0 });
      }
      const group = groups.get(file.category);
      group.rows.push({ file, index });
      group.bytes += Number(file.sizeBytes) || 0;
    });
    return [...groups.values()];
  }

  function detailView(result) {
    const { app, files } = result;
    const groups = groupFiles(files);
    const totalBytes = groups.reduce((sum, group) => sum + group.bytes, 0);
    const unsure = files.filter((file) => file.review).length;

    const warning = result.running
      ? `<div class="notice">${icon('warning', 16)}<span><strong>${esc(app.name)} is still running.</strong> Quit it first, or it may write some of these files again.</span></div>`
      : '';

    const segments = groups.map((group, index) => `<button class="segment" type="button" data-jump="${index}" style="flex-grow:${totalBytes ? group.bytes / totalBytes : 1}" title="${esc(group.category)}, ${formatBytes(group.bytes)}" aria-label="Show ${esc(group.category)}, ${formatBytes(group.bytes)}">
        <span class="segment-bar"><span class="segment-fill"></span></span>
        <span class="segment-label"><b>${esc(group.category)}</b><span>${formatBytes(group.bytes)}</span></span>
      </button>`).join('');

    const sections = groups.map((group, index) => `<section class="file-group" data-group="${index}">
        <div class="group-head">
          ${group.rows.length > 1 ? `<label class="check-hit">
            <input class="check" type="checkbox" data-group-check="${index}" aria-label="All ${esc(group.category)} files" />
            <span class="check-ui">${icon('check', 12)}${icon('minus', 12)}</span>
          </label>` : '<span class="check-hit"></span>'}
          <h2>${esc(group.category)}</h2>
          <span class="group-hint">${esc(CATEGORY_HINTS[group.category] || CATEGORY_HINTS.Other)}</span>
          ${group.rows.length > 1 ? `<span class="file-size">${formatBytes(group.bytes)}</span>` : ''}
        </div>
        ${group.rows.map(({ file, index: fileIndex }) => fileRowHtml(file, fileIndex, state.selected.has(file.path))).join('')}
      </section>`).join('');

    return `<div class="detail-view">
      ${detailHeadHtml(app, true)}
      ${warning}
      <section class="space-map" aria-label="Space used by ${esc(app.name)}">
        <div class="map-head">
          <strong>${formatBytes(totalBytes)}</strong>
          <span>${files.length === 1 ? 'in the app itself, no leftover files found' : `in ${files.length} items`}</span>
          <span class="map-kept" id="map-kept"></span>
        </div>
        <div class="map-segments">${segments}</div>
      </section>
      <div class="list-tools">
        <span>${unsure ? `${unsure === 1 ? '1 item' : `${unsure} items`} left unchecked. Another app may need ${unsure === 1 ? 'it' : 'them'}.` : 'Uncheck anything you want to keep.'}</span>
        <button class="text-btn" id="select-all-btn" type="button" data-action="select-all">Select all</button>
        <button class="text-btn" id="select-none-btn" type="button" data-action="select-none">Deselect all</button>
      </div>
      ${sections}
    </div>`;
  }

  function renderMain() {
    const content = $('content');
    content.classList.toggle('is-empty', !state.scanning && !state.result);
    if (state.scanning) {
      content.innerHTML = scanningView();
    } else if (state.result) {
      content.innerHTML = detailView(state.result);
    } else {
      content.innerHTML = emptyView();
    }
    hydrateIcons(content);
    updateSelectionUi();
  }

  function removeLabel(count, permanent) {
    return permanent ? `Delete ${plural(count, 'item')}` : `Move ${plural(count, 'item')} to Trash`;
  }

  function updateSelectionUi() {
    const active = Boolean(state.result && !state.scanning);
    $('action-bar').classList.toggle('hidden', !active);
    if (!active) return;

    const { files } = state.result;
    const count = state.selected.size;
    const bytes = selectedBytes();
    const totalBytes = files.reduce((sum, file) => sum + (Number(file.sizeBytes) || 0), 0);

    $('selected-summary').innerHTML = `<strong>${formatBytes(bytes)}</strong> <span>${count} of ${files.length} selected</span>`;
    $('map-kept').textContent = count < files.length ? `Keeping ${formatBytes(totalBytes - bytes)}` : '';

    const removeBtn = $('remove-btn');
    removeBtn.disabled = count === 0 || state.removing;
    removeBtn.textContent = removeLabel(count, state.permanent);
    removeBtn.classList.toggle('danger', state.permanent);
    removeBtn.classList.toggle('primary', !state.permanent);

    document.querySelectorAll('#mode-switch [data-mode]').forEach((button) => {
      const checked = (button.dataset.mode === 'permanent') === state.permanent;
      button.setAttribute('aria-checked', String(checked));
      button.tabIndex = checked ? 0 : -1;
    });

    $('select-all-btn').disabled = count === files.length;
    $('select-none-btn').disabled = count === 0;

    document.querySelectorAll('.file-row').forEach((row) => {
      const file = files[Number(row.dataset.index)];
      if (!file) return;
      const checked = state.selected.has(file.path);
      row.classList.toggle('unchecked', !checked);
      row.querySelector('.check').checked = checked;
    });

    const segments = document.querySelectorAll('.segment');
    groupFiles(files).forEach((group, index) => {
      const chosen = group.rows.filter(({ file }) => state.selected.has(file.path));
      const chosenBytes = chosen.reduce((sum, { file }) => sum + (Number(file.sizeBytes) || 0), 0);
      const share = group.bytes ? chosenBytes / group.bytes : chosen.length / group.rows.length;
      segments[index].style.setProperty('--share', share);
      const check = document.querySelector(`[data-group-check="${index}"]`);
      if (!check) return;
      check.checked = chosen.length === group.rows.length;
      check.indeterminate = chosen.length > 0 && chosen.length < group.rows.length;
    });
  }

  function renderModal() {
    const root = $('modal-root');
    const wasOpen = !root.classList.contains('hidden');
    $('app').inert = Boolean(state.modal);
    if (!state.modal) {
      root.classList.add('hidden');
      root.innerHTML = '';
      if (wasOpen && state.result) $('remove-btn').focus({ preventScroll: true });
      return;
    }
    root.classList.remove('hidden');
    root.classList.toggle('is-open', wasOpen);
    root.innerHTML = state.modal.type === 'confirm'
      ? confirmModalHtml(state.modal)
      : resultModalHtml(state.modal);
    const target = root.querySelector('[data-autofocus]');
    if (target && !target.disabled) target.focus();
  }

  function confirmModalHtml(modal) {
    const { count, bytes, permanent, appName, running, paths } = modal;
    const subject = paths.some(isAppBundle) ? appName : `${plural(count, `${appName} file`)}`;
    const title = permanent ? `Delete ${subject} permanently?` : `Move ${subject} to the Trash?`;
    const amount = `${plural(count, 'item')}, ${formatBytes(bytes)}.`;
    const consequence = permanent
      ? "They skip the Trash, so this can't be undone."
      : 'You can put them back until you empty the Trash.';
    const runningNote = running
      ? `<div class="notice">${icon('warning', 16)}<span><strong>${esc(appName)} is still running.</strong> Quit it first, or it may write some of these files again.</span></div>`
      : '';
    const disabled = state.removing ? 'disabled' : '';
    return `<div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="modal-title" aria-describedby="modal-text">
      <h2 id="modal-title">${esc(title)}</h2>
      <p id="modal-text"><strong>${amount}</strong> ${consequence}</p>
      ${runningNote}
      <div class="modal-actions">
        <button class="btn" type="button" data-modal-action="cancel" ${disabled} data-autofocus>Cancel</button>
        <button class="btn ${permanent ? 'danger' : 'primary'}" type="button" data-modal-action="confirm" ${disabled}>
          ${state.removing ? `<span class="btn-spinner"></span><span>${permanent ? 'Deleting…' : 'Moving…'}</span>` : removeLabel(count, permanent)}
        </button>
      </div>
    </div>`;
  }

  function resultModalHtml(modal) {
    const { report, appName, paths } = modal;
    const failures = report.failures || [];
    const removedPaths = new Set(report.removedPaths || []);
    const appRemoved = paths.some((path) => isAppBundle(path) && removedPaths.has(path));
    const { removed, movedToTrash } = report;
    const size = formatBytes(report.freedBytes);
    const verb = movedToTrash ? 'moved to the Trash' : 'deleted';
    const spaceNote = movedToTrash ? `Empty the Trash to free ${size}.` : `${size} freed.`;

    let title;
    let description;
    if (removed === 0) {
      title = 'Nothing was removed';
      description = failures.length
        ? 'macOS blocked every selected item. The reasons are below.'
        : 'The selected items are still in place.';
    } else if (failures.length) {
      title = appRemoved ? `${appName} removed, some files remain` : `Some ${appName} files remain`;
      description = `${removed} of ${plural(paths.length, 'item')} ${verb}. ${spaceNote} You can remove the rest yourself in Finder.`;
    } else if (appRemoved) {
      title = `${appName} is uninstalled`;
      description = `${plural(removed, 'item')} ${verb}. ${spaceNote}`;
    } else {
      title = `${appName} files removed`;
      description = `${plural(removed, 'item')} ${verb}. ${spaceNote} The app itself is still installed.`;
    }

    const failureBox = failures.length
      ? `<div class="failure-box">
          <h3>${plural(failures.length, 'item')} couldn't be removed</h3>
          <div class="failure-list" tabindex="0">
            ${failures.map((failure) => `<div class="failure-row"><strong title="${esc(failure.path)}">${esc(baseName(failure.path))}</strong><span>${esc(failure.message)}</span></div>`).join('')}
          </div>
        </div>`
      : '';

    return `<div class="modal" role="dialog" aria-modal="true" aria-labelledby="modal-title">
      <h2 id="modal-title">${esc(title)}</h2>
      <p>${esc(description)}</p>
      ${failureBox}
      <div class="modal-actions">
        <button class="btn strong" type="button" data-modal-action="close" data-autofocus>Done</button>
      </div>
    </div>`;
  }

  function renderAll() {
    renderSidebar();
    renderMain();
    renderModal();
  }

  async function loadApps({ silent = false } = {}) {
    if (!silent) {
      state.appsLoading = true;
      state.appsError = null;
      renderSidebar();
    }
    try {
      const apps = await invoke('list_apps');
      state.apps = Array.isArray(apps) ? apps : [];
      state.appsError = null;
    } catch (error) {
      state.appsError = errText(error);
      if (silent) showToast(`Couldn't refresh applications: ${state.appsError}`, 'error');
    } finally {
      state.appsLoading = false;
      renderSidebar();
    }
  }

  async function refreshApps() {
    if (state.appsLoading) return;
    const button = $('refresh-btn');
    button.classList.add('spinning');
    await loadApps({ silent: true });
    button.classList.remove('spinning');
    if (state.selectedPath) {
      const exists = state.apps.some((app) => app.path === state.selectedPath);
      if (exists) {
        await selectApp(state.selectedPath);
      } else {
        state.selectedPath = null;
        state.result = null;
        state.selected = new Set();
        state.scanning = false;
        state.permanent = false;
        state.scanToken += 1;
        renderAll();
      }
    }
  }

  async function selectApp(path) {
    if (!path) return;
    const token = state.scanToken + 1;
    state.scanToken = token;
    state.selectedPath = path;
    state.scanning = true;
    state.result = null;
    state.selected = new Set();
    state.permanent = false;
    state.modal = null;
    renderAll();

    try {
      const result = await invoke('scan_app', { path });
      if (token !== state.scanToken) return;
      state.result = result;
      state.selected = new Set(result.files.filter((file) => !file.review).map((file) => file.path));
      state.scanning = false;
      state.permanent = false;
      renderAll();
      $('content').scrollTop = 0;
    } catch (error) {
      if (token !== state.scanToken) return;
      state.scanning = false;
      state.result = null;
      state.selectedPath = null;
      state.selected = new Set();
      renderAll();
      showToast(errText(error), 'error');
    }
  }

  async function chooseApplication() {
    if (picking) return;
    picking = true;
    try {
      const path = await invoke('pick_app');
      if (path) {
        if (!state.apps.some((app) => app.path === path)) {
          await loadApps({ silent: true });
        }
        await selectApp(path);
      }
    } catch (error) {
      showToast(errText(error), 'error');
    } finally {
      picking = false;
    }
  }

  async function revealPath(path) {
    try {
      await invoke('reveal_in_finder', { path });
    } catch (error) {
      showToast(errText(error), 'error');
    }
  }

  function focusSearch() {
    const input = $('search');
    input.focus();
    input.select();
  }

  function toggleFile(index) {
    if (!state.result) return;
    const file = state.result.files[index];
    if (!file) return;
    if (state.selected.has(file.path)) {
      state.selected.delete(file.path);
    } else {
      state.selected.add(file.path);
    }
    updateSelectionUi();
  }

  function openConfirm() {
    if (!state.result || state.selected.size === 0) return;
    const files = selectedFiles();
    state.modal = {
      type: 'confirm',
      appName: state.result.app.name,
      paths: files.map((file) => file.path),
      count: files.length,
      bytes: selectedBytes(),
      permanent: state.permanent,
      running: Boolean(state.result.running),
    };
    renderModal();
  }

  function closeModal() {
    if (state.removing) return;
    state.modal = null;
    renderModal();
  }

  async function confirmRemoval() {
    if (!state.modal || state.modal.type !== 'confirm' || state.removing) return;
    const modal = state.modal;
    state.removing = true;
    renderModal();
    try {
      const report = await invoke('remove_paths', { paths: modal.paths, permanent: modal.permanent });
      state.removing = false;
      state.modal = {
        type: 'result',
        appName: modal.appName,
        paths: modal.paths,
        report,
      };
      state.result = null;
      state.selected = new Set();
      state.selectedPath = null;
      state.scanning = false;
      state.permanent = false;
      state.scanToken += 1;
      renderAll();
      loadApps({ silent: true });
    } catch (error) {
      state.removing = false;
      state.modal = null;
      renderModal();
      showToast(errText(error), 'error');
    }
  }

  function setDragOverlay(visible) {
    if (state.dragOver === visible) return;
    state.dragOver = visible;
    $('drop-overlay').classList.toggle('active', visible);
  }

  function handleDroppedPaths(paths) {
    const appPath = (paths || [])
      .map((path) => String(path).replace(/\/+$/, ''))
      .find((path) => path.toLowerCase().endsWith('.app'));
    if (!appPath) {
      showToast('Drop an application (.app) to scan it.', 'error');
      return;
    }
    selectApp(appPath);
  }

  async function initDragDrop() {
    try {
      const webview = tauri.webview && tauri.webview.getCurrentWebview
        ? tauri.webview.getCurrentWebview()
        : null;
      if (webview && typeof webview.onDragDropEvent === 'function') {
        await webview.onDragDropEvent((event) => {
          const payload = event.payload || {};
          if (payload.type === 'enter' || payload.type === 'over') {
            setDragOverlay(true);
          } else if (payload.type === 'leave') {
            setDragOverlay(false);
          } else if (payload.type === 'drop') {
            setDragOverlay(false);
            handleDroppedPaths(payload.paths);
          }
        });
        return;
      }
      if (tauri.event && typeof tauri.event.listen === 'function') {
        await tauri.event.listen('tauri://drag-enter', () => setDragOverlay(true));
        await tauri.event.listen('tauri://drag-over', () => setDragOverlay(true));
        await tauri.event.listen('tauri://drag-leave', () => setDragOverlay(false));
        await tauri.event.listen('tauri://drag-drop', (event) => {
          setDragOverlay(false);
          handleDroppedPaths(event.payload && event.payload.paths);
        });
      }
    } catch (error) {
      console.warn('Drag and drop is unavailable:', error);
    }
  }

  function onContentClick(event) {
    const actionEl = event.target.closest('[data-action]');
    if (actionEl) {
      const action = actionEl.dataset.action;
      if (action === 'pick') {
        chooseApplication();
        return;
      }
      if (action === 'select-all' && state.result) {
        state.result.files.forEach((file) => state.selected.add(file.path));
        updateSelectionUi();
        return;
      }
      if (action === 'select-none' && state.result) {
        state.selected.clear();
        updateSelectionUi();
        return;
      }
    }
    const reveal = event.target.closest('[data-reveal]');
    if (reveal) {
      revealPath(reveal.dataset.reveal);
      return;
    }
    const segment = event.target.closest('[data-jump]');
    if (segment) {
      const group = document.querySelector(`[data-group="${segment.dataset.jump}"]`);
      const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (group) group.scrollIntoView({ behavior: reduced ? 'auto' : 'smooth', block: 'start' });
      return;
    }
    if (event.target.closest('.check-hit')) return;
    const row = event.target.closest('.file-row');
    if (row) toggleFile(Number(row.dataset.index));
  }

  function onContentChange(event) {
    const checkbox = event.target.closest('.check');
    if (!checkbox || !state.result) return;
    const { files } = state.result;
    const targets = checkbox.dataset.groupCheck !== undefined
      ? groupFiles(files)[Number(checkbox.dataset.groupCheck)].rows.map(({ file }) => file)
      : [files[Number(checkbox.dataset.index)]];
    targets.forEach((file) => {
      if (checkbox.checked) state.selected.add(file.path);
      else state.selected.delete(file.path);
    });
    updateSelectionUi();
  }

  function setPermanent(permanent) {
    if (!state.result) return;
    state.permanent = permanent;
    updateSelectionUi();
  }

  // Up and Down walk the app list, starting from the search field.
  function onSidebarArrows(event) {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const rows = [...document.querySelectorAll('.app-row')];
    const current = rows.indexOf(document.activeElement);
    event.preventDefault();
    if (event.key === 'ArrowUp' && current <= 0) {
      $('search').focus();
      return;
    }
    const next = rows[current + (event.key === 'ArrowDown' ? 1 : -1)];
    if (next) next.focus();
  }

  function onModalClick(event) {
    const actionEl = event.target.closest('[data-modal-action]');
    if (actionEl) {
      const action = actionEl.dataset.modalAction;
      if (action === 'close' || action === 'cancel') closeModal();
      else if (action === 'confirm') confirmRemoval();
      return;
    }
    if (event.target.id === 'modal-root') closeModal();
  }

  function onKeyDown(event) {
    const meta = event.metaKey || event.ctrlKey;
    if (meta && event.key.toLowerCase() === 'f') {
      event.preventDefault();
      if (!state.modal) focusSearch();
      return;
    }
    if (event.key === 'Escape') {
      if (state.modal) {
        closeModal();
        return;
      }
      const search = $('search');
      if (document.activeElement === search && search.value) {
        search.value = '';
        state.query = '';
        renderSidebar();
      } else if (document.activeElement === search) {
        search.blur();
      }
    }
  }

  function bindEvents() {
    $('search').addEventListener('input', (event) => {
      state.query = event.target.value;
      renderSidebar();
    });
    $('search').addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        const first = document.querySelector('.app-row');
        if (first) selectApp(first.dataset.path);
      }
    });
    $('clear-search').addEventListener('click', () => {
      const input = $('search');
      input.value = '';
      state.query = '';
      renderSidebar();
      input.focus();
    });
    $('app-list').addEventListener('click', (event) => {
      const retry = event.target.closest('[data-action="retry-apps"]');
      if (retry) {
        loadApps();
        return;
      }
      const row = event.target.closest('.app-row');
      if (row) selectApp(row.dataset.path);
    });
    $('refresh-btn').addEventListener('click', refreshApps);
    $('add-app').addEventListener('click', chooseApplication);
    $('content').addEventListener('click', onContentClick);
    $('content').addEventListener('change', onContentChange);
    $('search').addEventListener('keydown', onSidebarArrows);
    $('app-list').addEventListener('keydown', onSidebarArrows);
    $('mode-switch').addEventListener('click', (event) => {
      const button = event.target.closest('[data-mode]');
      if (button) setPermanent(button.dataset.mode === 'permanent');
    });
    $('mode-switch').addEventListener('keydown', (event) => {
      if (!event.key.startsWith('Arrow')) return;
      event.preventDefault();
      setPermanent(!state.permanent);
      document.querySelector('#mode-switch [aria-checked="true"]').focus();
    });
    $('remove-btn').addEventListener('click', openConfirm);
    $('modal-root').addEventListener('click', onModalClick);
    document.addEventListener('keydown', onKeyDown);
  }

  function init() {
    bindEvents();
    renderAll();
    initDragDrop();
    loadApps();
  }

  init();
})();
