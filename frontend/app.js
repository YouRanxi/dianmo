// mdrs front end: paints the Rust view payload and reports the caret.
//
// The document lives in the Rust engine. The DOM is still the editing surface, so
// every browser edit is read back verbatim and posted to /api/edit; the reply
// repaints. Hidden markdown markers stay in the DOM as text nodes, which is what
// makes the read-back exact.

(function () {

  // Android shell: there is no local HTTP server inside the app, so /api/* is
  // forwarded to the same Rust routing table through the injected bridge.
  var nativeBridge = window.mdrs && typeof window.mdrs.api === "function" ? window.mdrs : null;
  if (nativeBridge) {
    var rawFetch = window.fetch.bind(window);
    window.fetch = function (input, init) {
      var url = typeof input === "string" ? input : (input && input.url) || "";
      var at = url.indexOf("/api/");
      if (at < 0) return rawFetch(input, init);
      var method = (init && init.method) || "GET";
      var body = (init && init.body) || "";
      try {
        var text = nativeBridge.api(method, url.slice(at), String(body));
        return Promise.resolve(new Response(text == null ? "{}" : String(text), {
          status: 200,
          headers: { "Content-Type": "application/json" }
        }));
      } catch (e) {
        return Promise.reject(e);
      }
    };
  }

  "use strict";

  function prefersReducedMotion() {
    return document.documentElement.getAttribute("data-reduced-motion") === "1";
  }

  (function syncReducedMotion() {
    if (!window.matchMedia) return;
    var mql = window.matchMedia("(prefers-reduced-motion: reduce)");
    var apply = function () {
      if (mql.matches) document.documentElement.setAttribute("data-reduced-motion", "1");
      else document.documentElement.removeAttribute("data-reduced-motion");
    };
    apply();
    if (mql.addEventListener) mql.addEventListener("change", apply);
  })();

  function getViewportSize() {
    var vv = window.visualViewport;
    return {
      w: vv ? Math.floor(vv.width) : window.innerWidth,
      h: vv ? Math.floor(vv.height) : window.innerHeight
    };
  }

  function positionFloatingMenu(menuEl, x, y) {
    if (!menuEl) return;
    menuEl.className = menuEl.className.replace(/\bis-hidden\b/g, "").trim() || "ctx-menu";
    menuEl.setAttribute("aria-hidden", "false");
    var vp = getViewportSize();
    var w = menuEl.offsetWidth || 180;
    var h = menuEl.offsetHeight || 200;
    var left = Math.max(8, Math.min(x, vp.w - w - 8));
    var top = Math.max(8, Math.min(y, vp.h - h - 8));
    menuEl.style.left = left + "px";
    menuEl.style.top = top + "px";
  }

  function syncModalBodyLock() {
    var ids = ["settings", "quick", "pdf-modal", "img-modal", "paste-img-modal", "dialog"];
    var anyOpen = false;
    for (var i = 0; i < ids.length; i++) {
      var m = document.getElementById(ids[i]);
      if (m && m.className.indexOf("is-hidden") < 0) { anyOpen = true; break; }
    }
    document.body.classList.toggle("modal-open", anyOpen);
  }

  function activeTopModal() {
    var order = ["quick", "dialog", "pdf-modal", "paste-img-modal", "img-modal", "settings"];
    for (var i = 0; i < order.length; i++) {
      var m = document.getElementById(order[i]);
      if (m && m.className.indexOf("is-hidden") < 0) return m;
    }
    return null;
  }

  document.addEventListener("keydown", function (ev) {
    if (ev.key !== "Tab") return;
    var modal = activeTopModal();
    if (!modal) return;
    var focusables = modal.querySelectorAll('button:not([disabled]):not(.is-hidden), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])');
    var list = [];
    for (var i = 0; i < focusables.length; i++) {
      if (focusables[i].offsetParent !== null) list.push(focusables[i]);
    }
    if (!list.length) return;
    var first = list[0];
    var last = list[list.length - 1];
    if (!modal.contains(document.activeElement)) {
      ev.preventDefault();
      first.focus();
      return;
    }
    if (ev.shiftKey && document.activeElement === first) {
      ev.preventDefault();
      last.focus();
    } else if (!ev.shiftKey && document.activeElement === last) {
      ev.preventDefault();
      first.focus();
    }
  }, true);

  var write = document.getElementById("write");
  var scroller = document.getElementById("scroller");
  var outlineEl = document.getElementById("outline");
  var resultsEl = document.getElementById("results");
  var statsEl = document.getElementById("stats");
  var pathEl = document.getElementById("fpath");
  var titleEl = document.getElementById("doc-title");
  var dirtyEl = document.getElementById("dirty");
  var sidebar = document.getElementById("sidebar");
  var qInput = document.getElementById("q");
  var sourceBtn = document.getElementById("btn-source");

  var state = {
    view: null, meta: null, active: -1, source: false,
    table: null, tableLines: {}, blockLines: {}, docLines: null,
    keymap: {}, keymapDefaults: null, accelToCmd: {},
    folder: "", treeCache: {}, expanded: {}, focus: false, typewriter: false, readonly: false, recent: [], pins: [],
  treeFilter: "",
  sortBy: (localStorage.getItem("mdrs.sort") || "name"),
    autosave: true, token: ""
  };

  function setDocLinesFromText(text) {
    if (typeof text !== "string") return;
    state.docLines = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
  }
  var autosaveTimer = 0;
  var recordingCmd = null;
  var lastActive = -1;
  var selectionTimer = 0;
  var composing = false;
  var editSeq = 0;
  var docEpoch = 0;
  var inFlight = false;
  var waiting = false;

  var connEl = document.getElementById("conn");
  window.__mdrsPerf = { lastPaint: 0, lines: 0 };
  var sideBackdrop = document.getElementById("side-backdrop");
  var userCollapsedSidebar = false;
  var lastViewportDesktop = window.innerWidth > 768;
  var lastSettingsDesktop = window.innerWidth >= 820;

  function syncBackdrop() {
    if (!sideBackdrop) return;
    var open = sidebar.className.indexOf("is-hidden") < 0 && window.innerWidth <= 768;
    sideBackdrop.className = "side-backdrop" + (open ? " is-on" : "");
  }
  function toggleSidebar() {
    var opening = sidebar.className.indexOf("is-hidden") >= 0;
    sidebar.className = opening ? "" : "is-hidden";
    if (window.innerWidth > 768) userCollapsedSidebar = !opening;
    syncBackdrop();
    if (typeof autoSizeInlineTitle === "function") {
      autoSizeInlineTitle();
      setTimeout(autoSizeInlineTitle, 360);
    }
  }
  var stopTreeDrag = function () {};

  function closeSidebarOnMobile() {
    stopTreeDrag();
    if (window.innerWidth <= 768 && sidebar.className.indexOf("is-hidden") < 0) {
      sidebar.className = "is-hidden";
      syncBackdrop();
    }
  }

  if (sideBackdrop) {
    sideBackdrop.addEventListener("click", function () { toggleSidebar(); });
  }

  var resizeTimer = 0;
  window.addEventListener("resize", function () {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(function () {
      var nowDesktop = window.innerWidth > 768;
      if (nowDesktop && !lastViewportDesktop && !userCollapsedSidebar) {
        sidebar.className = "";
      } else if (!nowDesktop && lastViewportDesktop) {
        sidebar.className = "is-hidden";
      }
      lastViewportDesktop = nowDesktop;
      syncBackdrop();
      if (typeof applyEffectiveFontSize === "function") applyEffectiveFontSize();
      var nowSettingsDesktop = window.innerWidth >= 820;
      if (nowSettingsDesktop !== lastSettingsDesktop) {
        lastSettingsDesktop = nowSettingsDesktop;
        if (typeof settingsOpen !== "undefined" && settingsOpen && typeof renderSetView === "function") {
          renderSetView(true);
        }
      }
    }, 120);
  });

  function applySideWidth(px) {
    var embedded = /[?&]embed=1/.test(location.search) || !!nativeBridge;
    if (embedded || window.innerWidth <= 768) {
      document.documentElement.style.removeProperty("--side-w");
      return;
    }
    var maxW = Math.max(200, Math.min(480, Math.floor(window.innerWidth * 0.45)));
    var clamped = Math.max(200, Math.min(maxW, Math.round(px || 260)));
    document.documentElement.style.setProperty("--side-w", clamped + "px");
  }

  (function initSidebarResizer() {
    var embedded = /[?&]embed=1/.test(location.search) || !!nativeBridge;
    var savedW = 260;
    try {
      var rawW = parseInt(localStorage.getItem("mdrs.sideWidth") || "", 10);
      if (!isNaN(rawW) && rawW >= 200 && rawW <= 480) savedW = rawW;
    } catch (e) {}
    applySideWidth(savedW);
    var resizer = document.getElementById("sidebar-resizer");
    if (!resizer || !sidebar || embedded) return;
    var dragging = false;
    var startX = 0;
    var startW = savedW;
    resizer.addEventListener("mousedown", function (ev) {
      if (window.innerWidth <= 768 || sidebar.className.indexOf("is-hidden") >= 0) return;
      ev.preventDefault();
      dragging = true;
      startX = ev.clientX;
      startW = sidebar.getBoundingClientRect().width || savedW;
      resizer.classList.add("is-dragging");
      document.body.classList.add("is-resizing-side");
    });
    window.addEventListener("mousemove", function (ev) {
      if (!dragging) return;
      var maxW = Math.max(200, Math.min(480, Math.floor(window.innerWidth * 0.45)));
      var next = Math.max(200, Math.min(maxW, Math.round(startW + (ev.clientX - startX))));
      savedW = next;
      applySideWidth(next);
      if (typeof autoSizeInlineTitle === "function") autoSizeInlineTitle();
    });
    window.addEventListener("mouseup", function () {
      if (!dragging) return;
      dragging = false;
      resizer.classList.remove("is-dragging");
      document.body.classList.remove("is-resizing-side");
      try { localStorage.setItem("mdrs.sideWidth", String(savedW)); } catch (e) {}
      if (typeof autoSizeInlineTitle === "function") autoSizeInlineTitle();
    });
    window.addEventListener("resize", function () {
      applySideWidth(savedW);
    });
  })();

  /// The phone shortcut bar only makes sense while the keyboard is up: it is
  /// a row of markdown inserts and undo/redo. Show it when the editor takes
  /// focus (that is what opens the keyboard) and take it away again on blur.
  (function trackKeyboardForMobileBar() {
    // embedMode is declared further down; decide it here instead of relying on
    // hoisting (the var only becomes truthy after that assignment).
    var embedded = /[?&]embed=1/.test(location.search) || !!nativeBridge;
    if (!embedded) return;
    var bar = document.getElementById("mobile-bar");
    if (!bar) return;
    // The editor is focused once at boot to place the caret; that is not the
    // user asking for a keyboard, so the bar stays hidden until a real touch.
    var armed = false;
    var kbSeenOpen = false;
    var show = function () {
      document.body.classList.add("kb-open");
      bar.setAttribute("aria-hidden", "false");
    };
    var hide = function () {
      document.body.classList.remove("kb-open");
      bar.setAttribute("aria-hidden", "true");
    };

    window.__mdrsImeVisibility = function (open) {
      if (open) {
        armed = true;
        kbSeenOpen = true;
        if (!state.readonly) show();
      } else {
        kbSeenOpen = false;
        hide();
      }
    };

    // A tap into the text (or onto the bar itself) is the only thing that opens
    // a keyboard; the focus the app sets at boot does not count.
    document.addEventListener("touchstart", function (ev) {
      var t = ev.target;
      if (!t || !t.closest) return;
      if (t.closest("#write") || t.closest("#mobile-bar")) {
        armed = true;
        show();
      }
    }, { passive: true });
    var editor = document.getElementById("write");
    if (editor) {
      editor.addEventListener("focus", function () { if (armed) show(); });
      editor.addEventListener("blur", function () {
        // a tap on the bar must not count as leaving the editor
        setTimeout(function () {
          var active = document.activeElement;
          if ((!active || !bar.contains(active)) && active !== editor) hide();
        }, 150);
      });
    }
    // some shells shrink the visual viewport instead of resizing the layout
    var vv = window.visualViewport;
    if (vv) {
      var check = function () {
        var diff = window.innerHeight - vv.height;
        if (diff > 140) {
          kbSeenOpen = true;
          show();
        } else if (kbSeenOpen && diff < 80) {
          kbSeenOpen = false;
          hide();
        }
      };
      vv.addEventListener("resize", check);
    }
    // keep focus (and the keyboard) when a button is pressed
    bar.addEventListener("mousedown", function (ev) { ev.preventDefault(); });
    hide();
  })();

  // Embedded (Android WebView) mode: there is no filesystem picker and no
  // download folder, so the path-based affordances are removed.
  var embedMode = /[?&]embed=1/.test(location.search) || !!nativeBridge;
  var desktopApp = !embedMode && (!!window.__DIANMO_DESKTOP__ || /[?&]desktop=1/.test(location.search));
  if (desktopApp) {
    document.body.classList.add("desktop-app");
  }
  if (embedMode) {
    document.body.classList.add("embed");
    // A phone has no keyboard: the shortcut section, its nav entry and the
    // shortcut wording in About are hidden by app.css. They are hidden rather
    // than removed because the keymap wiring below binds inside that section —
    // removing it left a null addEventListener and broke the whole boot.
    state.defaultSect = "editor";
    // The files tab stays: on Android it browses the SAF folder tree.
    ["btn-export", "btn-pdf", "btn-png", "btn-docx"].forEach(function (id) {
      var node = document.getElementById(id);
      if (!node) return;
      node.style.display = "none";
      // an empty group still leaves a sliver of padding on screen
      var group = node.parentElement;
      if (group && group.className.indexOf("bar-group") >= 0) group.style.display = "none";
    });
  }

  // Android calls this once a folder tree has been granted.
  window.__mdrsTreeReady = function () {
    var picked = nativeBridge && nativeBridge.treeRoot ? nativeBridge.treeRoot() : "";
    if (!picked) return;
    rememberFolder(picked);
    state.treeCache = {};
    state.expanded = {};
    state.expanded[picked] = true;
    loadDir(picked).then(function (r) {
      if (r && r.error) { alert(r.error); return; }
      openPanel("files");
      renderTree();
    });
  };

  // Android calls this after a SAF pick loaded the document into the engine.
  window.__mdrsPicked = function () {
    clearTimeout(autosaveTimer);
    fetch("/api/boot").then(function (r) { return r.json(); }).then(function (r) {
      if (typeof r.text === "string") setDocLinesFromText(r.text);
      paint(r.view);
      paintMeta(r.view, r.state);
      setCaret(0, 0);
      revealCurrentFile();
      if (settingsOpen && setPageNow === "history") loadSnapshots();
    });
  };

  // Hardware back button, called from the Android shell.
  window.__mdrsBack = function () {
    // A table being edited, open modals/menus, or the slash menu are "on top" of
    // the document: the back gesture should close them, not leave the app.
    if (state.table) { commitTable(); return true; }
    if (slashMenu && slashMenu.className.indexOf("is-hidden") < 0) { hideSlashMenu(); return true; }
    if (treeMenu && treeMenu.className.indexOf("is-hidden") < 0) { hideTreeMenu(); return true; }
    if (lineMenuEl && lineMenuEl.className.indexOf("is-hidden") < 0) { hideLineMenu(); return true; }
    if (ctxMenu && ctxMenu.className.indexOf("is-hidden") < 0) { hideCtxMenu(); return true; }
    var pasteModalEl = document.getElementById("paste-img-modal");
    if (pasteModalEl && pasteModalEl.className.indexOf("is-hidden") < 0) {
      var pasteCancelBtn = document.getElementById("paste-img-cancel");
      if (pasteCancelBtn) pasteCancelBtn.click(); else { pasteModalEl.className = "img-modal is-hidden"; syncModalBodyLock(); }
      return true;
    }
    if (imgModalEl && imgModalEl.className.indexOf("is-hidden") < 0) { closeImagePreview(); return true; }
    if (dialogEl && dialogEl.className.indexOf("is-hidden") < 0) { hideDialog(); return true; }
    if (pdfModalEl && pdfModalEl.className.indexOf("is-hidden") < 0) { closePdfModal(); return true; }
    if (quickEl && quickEl.className.indexOf("is-hidden") < 0) { closeQuick(); return true; }
    if (settingsOpen) { closeSettings(false); return true; }
    if (window.innerWidth <= 768 && sidebar.className.indexOf("is-hidden") < 0) { toggleSidebar(); return true; }
    return false;
  };

  // Keep the caret above the soft keyboard when the visual viewport shrinks.
  if (window.visualViewport) {
    window.visualViewport.addEventListener("resize", function () {
      if (document.activeElement !== write) return;
      var row = lineRow(domIndexOf(state.active));
      if (row) row.scrollIntoView({ block: "nearest" });
    });
  }

  if (window.innerWidth <= 768) {
    sidebar.className = "is-hidden";
  }
  window.addEventListener("resize", syncBackdrop);

  function setConn(ok) {
    if (!connEl) return;
    connEl.className = ok ? "conn" : "conn is-on";
    connEl.textContent = ok ? "" : "引擎未连接（重启 mdrs 后刷新页面）";
  }

  /// Immediate feedback while a request is in flight: a dead engine can take a
  /// couple of seconds to fail, and a silent button reads as "broken".
  function setConnBusy(label) {
    if (!connEl) return;
    connEl.className = "conn is-busy";
    connEl.textContent = label || "";
  }

  function api(path, body, opts) {
    // A dead engine can leave the request hanging on a stale keep-alive socket,
    // which would make the status bar look frozen. Bound every call — but the
    // cap is for the *local* engine; requests that go out to the internet (the
    // update check) need a much longer budget.
    // Whole-document calls on a many-thousand-line file can legitimately take
    // seconds; aborting them mid-flight looked like "engine disconnected".
    var noTimeout = opts && opts.timeout === 0;
    var budget = (opts && opts.timeout) ||
      (/^\/api\/export(\/pdf(-preview)?)?$/.test(path) ? 60000
        : /^\/api\/(edit|view|open|save|undo|redo|replace|table\/set|snapshots\/restore|search\/all|assets\/clean)$/.test(path) ? 20000 : 2500);
    var ctrl = (!noTimeout && typeof AbortController !== "undefined") ? new AbortController() : null;
    var timer = ctrl ? setTimeout(function () { ctrl.abort(); }, budget) : 0;
    var done = function () { if (timer) clearTimeout(timer); };
    var headers = { "Content-Type": "application/json" };
    if (state.token) headers["X-Mdrs-Token"] = state.token;
    return fetch(path, {
      method: "POST",
      headers: headers,
      body: JSON.stringify(body || {}),
      signal: ctrl ? ctrl.signal : undefined
    }).then(function (r) {
      done();
      setConn(true);
      return r.text().then(function (raw) {
        var payload = null;
        if (raw) {
          try { payload = JSON.parse(raw); } catch (ignore) {}
        }
        if (!r.ok) {
          return {
            error: (payload && payload.error) || ("HTTP " + r.status),
            status: r.status
          };
        }
        if (payload && payload.tabs) renderTabs(payload.tabs);
        return payload || {};
      });
    }).catch(function (e) {
      done();
      setConn(false);
      return { error: "network: " + (e && e.message ? e.message : "请求失败") };
    });
  }

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = text;
    return n;
  }

  // ----- painting -----

  var lineDomCache = {};

  function lineSignature(line) {
    var s = line.n + "\u0001" + line.cls;
    for (var i = 0; i < line.runs.length; i++) {
      s += "\u0002" + line.runs[i].c + "\u0003" + line.runs[i].t;
    }
    return s;
  }

  function buildLineRow(line, outline) {
    var row = el("div", "md-line " + line.cls);
    row.setAttribute("data-n", String(line.n));
    var raw = "";
    for (var r0 = 0; r0 < line.runs.length; r0++) raw += line.runs[r0].t;
    if (line.cls.indexOf("md-li") >= 0) {
      var lead = /^[ \t]*/.exec(raw)[0];
      var level = Math.min(5, Math.floor(lead.replace(/\t/g, "  ").length / 2));
      row.style.setProperty("--li", String(level));
      row.setAttribute("data-level", String(level));
      if (line.cls.indexOf("md-ordered") >= 0) {
        var om = /^[ \t]*(\d+)([.)])/.exec(raw);
        if (om) {
          row.setAttribute("data-num", om[1]);
          row.setAttribute("data-sep", om[2]);
        }
      }
    } else if (line.cls.indexOf("md-quote") >= 0) {
      var qm = /^[ \t]*(?:>[ \t]*)+/.exec(raw);
      var qdepth = qm ? Math.min(4, (qm[0].match(/>/g) || []).length) : 1;
      row.style.setProperty("--qd", String(qdepth));
      row.setAttribute("data-qdepth", String(qdepth));
      var cm = /^[ \t]*(?:>[ \t]*)*\[!([a-zA-Z]+)\]/.exec(raw);
      if (cm) row.setAttribute("data-callout", cm[1].toLowerCase());
    } else if (line.cls.indexOf("md-toc") >= 0 && line.cls.indexOf("is-active") < 0) {
      var tocBox = el("div", "md-toc-box");
      tocBox.setAttribute("data-ui", "1");
      tocBox.setAttribute("contenteditable", "false");
      var tocTitle = el("div", "md-toc-title", "目录");
      tocBox.appendChild(tocTitle);
      var heads = outline || (state.view && state.view.outline) || [];
      if (!heads.length) {
        tocBox.appendChild(el("div", "md-toc-empty", "（文档暂无标题）"));
      } else {
        for (var hi = 0; hi < heads.length; hi++) {
          var h = heads[hi];
          var item = el("button", "md-toc-item lv" + h.level, h.text);
          item.setAttribute("type", "button");
          item.setAttribute("data-line", String(h.line));
          tocBox.appendChild(item);
        }
      }
      row.appendChild(tocBox);
    }
    var hasText = false;
    for (var j = 0; j < line.runs.length; j++) {
      var run = line.runs[j];
      if (run.t) hasText = true;
      var span = el("span", run.c, run.t);
      if (run.c.indexOf("md-fn-ref") >= 0) {
        var m = /^\[\^([^\]]+)\]$/.exec(run.t);
        if (m) span.setAttribute("data-fn", m[1]);
      } else if (run.c.indexOf("md-fn-def") >= 0) {
        var d = /^\[\^([^\]]+)\]:?$/.exec(run.t);
        if (d) span.setAttribute("data-fn", d[1]);
      } else if (run.c.indexOf("md-math") >= 0 && line.cls.indexOf("is-active") < 0 && window.katex) {
        try {
          var isDisplay = run.c.indexOf("md-math-display") >= 0;
          var kbox = el("span", isDisplay ? "md-katex-inline is-display" : "md-katex-inline");
          kbox.setAttribute("data-ui", "1");
          kbox.setAttribute("contenteditable", "false");
          kbox.innerHTML = window.katex.renderToString(run.t.trim(), { displayMode: isDisplay, throwOnError: false, strict: false });
          span.classList.add("has-katex");
          span.appendChild(kbox);
        } catch (e) {}
      } else if (run.c.indexOf("md-wiki-img") >= 0 && line.cls.indexOf("is-active") < 0) {
        var rawWiki = (run.t || "").trim();
        var pipeIdx = rawWiki.indexOf("|");
        var wSrc = (pipeIdx >= 0 ? rawWiki.slice(0, pipeIdx) : rawWiki).trim();
        var wMeta = pipeIdx >= 0 ? rawWiki.slice(pipeIdx + 1).trim() : "";
        var isWidth = /^\d+(?:px)?$/i.test(wMeta);
        var wCard = buildImageCard(wSrc, (wMeta && !isWidth) ? wMeta : wSrc, (!isWidth ? wMeta : ""), isWidth ? parseInt(wMeta, 10) : 0);
        if (wCard) {
          span.classList.add("has-img");
          span.appendChild(wCard);
        }
      } else if (run.c.indexOf("md-img") >= 0 && line.cls.indexOf("is-active") < 0) {
        var urlRun = line.runs[j + 3];
        if (urlRun && urlRun.c === "md-url" && urlRun.t) {
          var imgCard = buildImageCard(urlRun.t.trim(), run.t || "", run.t || "", 0);
          if (imgCard) {
            span.classList.add("has-img");
            span.appendChild(imgCard);
          }
        }
      }
      row.appendChild(span);
      if (run.c === "md-marker" && run.t === "![" && line.cls.indexOf("is-active") < 0) {
        var r1 = line.runs[j + 1], r2 = line.runs[j + 2], r3 = line.runs[j + 3];
        if (r1 && r1.c === "md-marker" && r1.t === "]" && r2 && r2.c === "md-marker" && r2.t === "(" && r3 && r3.c === "md-url" && r3.t) {
          var emptyImgCard = buildImageCard(r3.t.trim(), "", "", 0);
          if (emptyImgCard) row.appendChild(emptyImgCard);
        }
      }
    }
    if (!hasText) {
      row.replaceChildren();
      row.appendChild(document.createElement("br"));
    }
    return row;
  }

  function buildImageCard(src, alt, caption, maxWidthPx) {
    if (!src || /^(javascript:|vbscript:)/i.test(src)) return null;
    var resolved = /^(https?:\/\/|data:image\/)/i.test(src)
      ? src
      : "/api/asset?path=" + encodeURIComponent(src);
    var wrap = el("span", "md-img-card");
    wrap.setAttribute("data-ui", "1");
    wrap.setAttribute("contenteditable", "false");
    var img = document.createElement("img");
    img.src = resolved;
    img.alt = alt || "";
    img.loading = "lazy";
    if (maxWidthPx > 0) img.style.maxWidth = maxWidthPx + "px";
    wrap.appendChild(img);
    if (!/^data:/i.test(src)) {
      var jumpBtn = el("button", "md-img-jump", "引用 / 大图");
      jumpBtn.setAttribute("type", "button");
      jumpBtn.setAttribute("data-ui", "1");
      jumpBtn.setAttribute("title", "查看原图与引用笔记路径（也可 Ctrl+点击图片）");
      jumpBtn.addEventListener("mousedown", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
      });
      jumpBtn.addEventListener("click", function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        if (typeof openNoteImagePreview === "function") openNoteImagePreview(src);
      });
      wrap.appendChild(jumpBtn);
      img.addEventListener("click", function (ev) {
        if (ev.ctrlKey || ev.metaKey || state.readonly) {
          ev.preventDefault();
          ev.stopPropagation();
          if (typeof openNoteImagePreview === "function") openNoteImagePreview(src);
        }
      });
    }
    if (caption) wrap.appendChild(el("span", "md-img-cap", caption));
    return wrap;
  }

  function outlineSignature(outline) {
    if (!outline || !outline.length) return "";
    var s = "";
    for (var i = 0; i < outline.length; i++) {
      s += outline[i].level + ":" + outline[i].line + ":" + outline[i].text + "|";
    }
    return s;
  }

  // ----- large-document windowing -----
  //
  // Above VIRTUAL_LINES the editor renders only a window of rows and reserves
  // the rest with two spacer divs, so a 20k-line file costs ~400 nodes instead
  // of 20k. Text integrity is preserved because readText() rebuilds the lines
  // outside the window from the view payload (they cannot have been edited:
  // only rendered rows take input).

  var VIRTUAL_LINES = 3000;
  var WINDOW_SIZE = 400;

  /// Splice a windowed view response into the full view the client holds.
  /// The server sends only the lines (and blocks/tables/rendered blocks) that
  /// touch the requested range; everything else stays as it was.
  function mergeViewWindow(win) {
    var v = state.view;
    if (!v || !v.lines || !win || !win.windowed) return v;
    var oldLen = v.lines.length;
    var from = Math.max(0, Math.min(win.from || 0, oldLen));
    var to = Math.max(from, Math.min(win.to || 0, win.total));
    var delta = win.total - oldLen;
    var oldTo = Math.max(from, Math.min(oldLen, to - delta));
    var tail = v.lines.slice(oldTo);
    if (delta !== 0) {
      for (var t = 0; t < tail.length; t++) {
        tail[t] = Object.assign({}, tail[t], { n: tail[t].n + delta });
      }
    }
    var merged = v.lines.slice(0, from).concat(win.lines || [], tail);
    if (merged.length !== win.total) {
      merged = merged.slice(0, win.total);
      for (var i = merged.length; i < win.total; i++) {
        merged.push({ n: i, cls: "", runs: [], unknown: true });
      }
    }
    v.lines = merged;
    var splice = function (oldArr, newArr) {
      var kept = [];
      var src = oldArr || [];
      for (var j = 0; j < src.length; j++) {
        var x = src[j];
        if (x.end < from) {
          kept.push(x);
        } else if (x.start >= oldTo) {
          kept.push(delta === 0 ? x : Object.assign({}, x, { start: x.start + delta, end: x.end + delta }));
        }
      }
      return kept.concat(newArr || []).sort(function (a, b) { return a.start - b.start; });
    };
    v.blocks = splice(v.blocks, win.blocks);
    v.tables = splice(v.tables, win.tables);
    v.render_blocks = splice(v.render_blocks, win.render_blocks);
    if (win.title) v.title = win.title;
    if (win.stats) v.stats = win.stats;
    v.active = win.active;
    return v;
  }

  var unknownLoading = false;
  /// True when [start,end) contains lines the server replaced with placeholders.
  function hasUnknown(start, end) {
    var lines = (state.view && state.view.lines) || [];
    for (var i = Math.max(0, start); i < Math.min(end, lines.length); i++) {
      if (lines[i] && lines[i].unknown) return true;
    }
    return false;
  }

  /// Fill a placeholder range from the server, then repaint once.
  function loadUnknownWindow(start, end) {
    if (unknownLoading) return;
    unknownLoading = true;
    api("/api/view", { from: start, to: end, active: state.active }).then(function (r) {
      unknownLoading = false;
      if (!r || !r.view || !r.view.windowed) return;
      mergeViewWindow(r.view);
      paint(state.view);
    }).catch(function () { unknownLoading = false; });
  }

  var outlineTimer = 0;
  /// Windowed responses carry no outline; refresh it once typing pauses.
  function scheduleOutlineRefresh() {
    clearTimeout(outlineTimer);
    outlineTimer = setTimeout(function () {
      api("/api/meta", { active: state.active }).then(function (r) {
        if (!r || !state.view) return;
        if (r.outline) state.view.outline = r.outline;
        if (r.stats) state.view.stats = r.stats;
        renderOutline(state.view);
      });
    }, 450);
  }

  function blockAtLine(view, idx) {
    var blocks = view.blocks || [];
    for (var i = 0; i < blocks.length; i++) {
      if (idx >= blocks[i].start && idx <= blocks[i].end) return blocks[i];
    }
    return null;
  }

  function computeWindow(view, anchor) {
    var total = view.lines.length;
    if (total <= VIRTUAL_LINES) return null;
    var span = Math.min(WINDOW_SIZE, total);
    var at = Math.max(0, Math.min(anchor || 0, total - 1));
    var start = Math.max(0, at - Math.floor(span * 0.4));
    var end = Math.min(total, start + span);
    start = Math.max(0, end - span);
    var a = blockAtLine(view, start);
    if (a) start = Math.min(start, a.start);
    var b = blockAtLine(view, end - 1);
    if (b) end = Math.min(total, Math.max(end, b.end + 1));
    return { start: start, end: end, total: total };
  }

  function spacer(height) {
    var d = document.createElement("div");
    d.className = "md-spacer";
    d.setAttribute("data-spacer", "1");
    d.setAttribute("contenteditable", "false");
    d.style.height = Math.max(0, Math.round(height)) + "px";
    return d;
  }

  function paint(view) {
    if (!view || !view.lines) return;
    var t0 = performance.now();
    state.view = view;
    // a windowed edit can leave the far side of the document as placeholders;
    // pull the part that is about to be shown instead of rendering blanks
    var need = computeWindow(view, state.active >= 0 ? state.active : 0);
    if (need && hasUnknown(need.start, need.end)) {
      loadUnknownWindow(need.start, need.end);
    }
    state.table = null;

    // the server marks the active line in the payload; prefer it over local state
    var anchor = (view.active !== null && view.active !== undefined)
      ? view.active
      : (state.active >= 0 ? state.active : 0);
    if (view.active !== null && view.active !== undefined) state.active = view.active;
    var win = computeWindow(view, anchor);
    state.window = win;

    var from = win ? win.start : 0;
    var to = win ? win.end : view.lines.length;
    var nextCache = {};
    var outSig = outlineSignature(view.outline);
    var desired = [];

    if (win && win.start > 0) {
      desired.push(spacer(win.start * (state.rowHeight || 30)));
    }
    for (var i = from; i < to; i++) {
      var line = view.lines[i];
      var sig = lineSignature(line) + (line.cls.indexOf("md-toc") >= 0 ? "\u0004" + outSig : "");
      var cached = lineDomCache[line.n];
      var row;
      if (cached && cached.sig === sig && cached.node && cached.node.parentNode === write && !cached.node.querySelector('.code-tooltip')) {
        row = cached.node;
      } else {
        row = buildLineRow(line, view.outline);
      }
      nextCache[line.n] = { sig: sig, node: row };
      desired.push(row);
    }
    if (win && win.end < win.total) {
      desired.push(spacer((win.total - win.end) * (state.rowHeight || 30)));
    }
    lineDomCache = nextCache;

    var cur = write.firstChild;
    for (var k = 0; k < desired.length; k++) {
      if (cur === desired[k]) {
        cur = cur.nextSibling;
        continue;
      }
      write.insertBefore(desired[k], cur || null);
    }
    while (cur) {
      var next = cur.nextSibling;
      write.removeChild(cur);
      cur = next;
    }

    var p1 = performance.now();
    decoratorPassQuotes();
    var p2 = performance.now();
    decorateTables(view);
    decorateRichBlocks(view);
    var p3 = performance.now();
    rebuildLineMap();
    var p4 = performance.now();
    applyFenceHighlight(view);
    setTimeout(refreshInlineMarkers, 0);
    var p5 = performance.now();

    if (win) measureRowHeight();

    if (window.__mdrsPerf) {
      window.__mdrsPerf.lastPaint = Math.round((p5 - t0) * 10) / 10;
      window.__mdrsPerf.lines = view.lines.length;
      window.__mdrsPerf.window = win;
      window.__mdrsPerf.phases = {
        build: Math.round((p1 - t0) * 10) / 10,
        quotes: Math.round((p2 - p1) * 10) / 10,
        decor: Math.round((p3 - p2) * 10) / 10,
        map: Math.round((p4 - p3) * 10) / 10,
        fence: Math.round((p5 - p4) * 10) / 10
      };
    }
  }

  /// Estimate one row's height from the rendered window, so spacers match.
  function measureRowHeight() {
    var rows = 0;
    var height = 0;
    for (var i = 0; i < write.children.length; i++) {
      var ch = write.children[i];
      if (ch.getAttribute && ch.getAttribute("data-spacer")) continue;
      rows += 1;
      height += ch.offsetHeight || 0;
      if (rows >= 40) break;
    }
    if (rows > 0 && height > 0) {
      var avg = height / rows;
      if (Math.abs(avg - (state.rowHeight || 0)) > 0.5) state.rowHeight = avg;
    }
  }

  /// Propagate data-callout from a `> [!TYPE]` header line to consecutive quote lines.
  function decoratorPassQuotes() {
    var activeCallout = "";
    for (var i = 0; i < write.children.length; i++) {
      var ch = write.children[i];
      if (ch.classList && ch.classList.contains("md-quote")) {
        var own = ch.getAttribute("data-callout");
        if (own) activeCallout = own;
        else if (activeCallout) ch.setAttribute("data-callout", activeCallout);
      } else {
        activeCallout = "";
      }
    }
  }

  var lastPaintedDocPath = "";

  function paintMeta(view, meta) {
    if (view && view.stats) {
      var s = view.stats;
      statsEl.innerHTML =
        '<span class="stat-pill" title="总词数（含 CJK 字数）"><svg viewBox="0 0 16 16"><path d="M3 3.5h10M3 8h6.5M3 12.5h8.5"/></svg><b>' + s.words + '</b> 词</span>' +
        '<span class="stat-pill" title="总字符数"><b>' + s.chars + '</b> 字</span>' +
        '<span class="stat-pill" title="总行数"><b>' + s.lines + '</b> 行</span>' +
        '<span class="stat-pill" title="预计阅读耗时"><svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="5.5"/><path d="M8 5v3.2l2.2 1.3"/></svg>约 <b>' + s.minutes + '</b> 分钟</span>';
      var curLeaf = (meta && meta.path) ? baseName(meta.path) : (state.meta && state.meta.path ? baseName(state.meta.path) : "");
      var dirtyDot = (embedMode && (meta ? meta.dirty : (state.meta && state.meta.dirty))) ? " •" : "";
      titleEl.textContent = (curLeaf || view.title || "未命名") + dirtyDot;
      titleEl.title = (meta && meta.path) ? (readablePath(meta.path) || titleEl.textContent) : titleEl.textContent;
    }
    if (meta) {
      var nextPath = meta.path || "";
      var pathChanged = nextPath !== lastPaintedDocPath;
      lastPaintedDocPath = nextPath;
      if (pathChanged || !meta.dirty) {
        if (typeof hideExtChangeBanner === "function") hideExtChangeBanner();
        if (pathChanged) extDeletedAcknowledgedPath = "";
      }
      state.meta = meta;
      dirtyEl.className = "dirty" + (meta.dirty && !embedMode ? " is-on" : "");
      var saveBtnEl = document.getElementById("btn-save");
      if (saveBtnEl) saveBtnEl.classList.toggle("is-dirty", !!meta.dirty);
      var name = meta.path ? baseName(meta.path) : "未命名";
      titleEl.textContent = name + (embedMode && meta.dirty ? " •" : "");
      titleEl.title = readablePath(meta.path) || name;
      var pText = readablePath(meta.path) || "未保存";
      pathEl.innerHTML =
        '<svg viewBox="0 0 16 16"><path d="M4 2.2h5.5L12.8 5.5v8.3a.8.8 0 0 1-.8.8H4a.8.8 0 0 1-.8-.8V3a.8.8 0 0 1 .8-.8Z"/><path d="M9.2 2.2v3.5h3.5"/></svg>' +
        '<span></span>';
      pathEl.lastChild.textContent = pText;
      pathEl.title = pText;
      scheduleAutoSave();
      if (meta.dirty) scheduleDraft();
      document.title = (meta.dirty ? "• " : "") + name + " — 点墨";
      if (pathChanged && typeof refreshBacklinks === "function") refreshBacklinks();
    }
    syncWelcomeHero();
    renderOutline(view);
  }

  function scheduleAutoSave() {
    clearTimeout(autosaveTimer);
    if (!state.autosave) return;
    if (!state.meta || !state.meta.dirty || !state.meta.path) return;
    var saveEpoch = docEpoch;
    var savePath = state.meta.path;
    autosaveTimer = setTimeout(function () {
      if (docEpoch !== saveEpoch) return;
      if (!state.autosave || !state.meta || !state.meta.dirty || state.meta.path !== savePath) return;
      if (state.table || inFlight || composing) { scheduleAutoSave(); return; }
      api("/api/save", { path: savePath }).then(function (r) {
        if (docEpoch !== saveEpoch) return;
        if (r && !r.error && r.state) {
          state.meta = r.state;
          dirtyEl.className = "dirty" + (r.state.dirty && !embedMode ? " is-on" : "");
          var saveBtnEl = document.getElementById("btn-save");
          if (saveBtnEl) saveBtnEl.classList.toggle("is-dirty", !!r.state.dirty);
          var fname = r.state.path ? baseName(r.state.path) : "未命名";
          titleEl.textContent = fname + (embedMode && r.state.dirty ? " •" : "");
          document.title = (r.state.dirty ? "• " : "") + fname + " — 点墨";
        }
      });
    }, 1800);
  }

  function setAutoSaveUi(on) {
    state.autosave = !!on;
    var btn = document.getElementById("btn-autosave");
    if (btn) {
      btn.className = "bar-switch" + (state.autosave ? " is-on" : "");
      btn.setAttribute("aria-checked", state.autosave ? "true" : "false");
    }
    var optAuto = document.getElementById("opt-autosave");
    if (optAuto) optAuto.checked = state.autosave;
    try { localStorage.setItem("mdrs.autosave", state.autosave ? "1" : "0"); } catch (e) {}
    scheduleAutoSave();
  }

  function setSourceUi(on) {
    state.source = !!on;
    sourceBtn.className = "status-btn" + (on ? " is-on" : "");
    sourceBtn.title = on ? "退出源码模式 (Ctrl+/)" : "源码模式 (Ctrl+/)";
  }

  var collapsedOutline = {};
  var lastOutlineView = null;

  function outlineHeadingKeys(outline) {
    var counts = {};
    var keys = [];
    for (var i = 0; i < outline.length; i++) {
      var h = outline[i];
      var base = h.level + ":" + h.text;
      var n = (counts[base] || 0) + 1;
      counts[base] = n;
      keys.push(base + "#" + n);
    }
    return keys;
  }

  function outlineDescendantCounts(outline) {
    var counts = [];
    for (var i = 0; i < outline.length; i++) {
      var n = 0;
      for (var j = i + 1; j < outline.length; j++) {
        if (outline[j].level <= outline[i].level) break;
        n += 1;
      }
      counts.push(n);
    }
    return counts;
  }

  function outlineActiveIndex(outline, srcLineNo) {
    var activeIdx = -1;
    for (var a = 0; a < outline.length; a++) {
      if (outline[a].line <= srcLineNo) activeIdx = a;
    }
    return activeIdx;
  }

  function renderOutline(view) {
    if (!view || !view.outline) return;
    lastOutlineView = view;
    var outline = view.outline;
    outlineEl.replaceChildren();
    if (!outline.length) {
      var empty = el("div", "outline-empty");
      empty.innerHTML = '<svg viewBox="0 0 16 16"><path d="M3 4h10M3 8h7M3 12h8.5"/></svg>'
        + '<div class="outline-empty-title">暂无标题</div>'
        + '<div class="outline-empty-sub">输入 # 创建文档标题</div>';
      outlineEl.appendChild(empty);
      return;
    }

    var keys = outlineHeadingKeys(outline);
    var subCounts = outlineDescendantCounts(outline);
    var minLevel = 6;
    var hasCollapsible = false;
    var anyExpanded = false;
    for (var k = 0; k < outline.length; k++) {
      if (outline[k].level < minLevel) minLevel = outline[k].level;
      if (subCounts[k] > 0) {
        hasCollapsible = true;
        if (!collapsedOutline[keys[k]]) anyExpanded = true;
      }
    }

    var bar = el("div", "outline-bar");
    var barTop = el("div", "outline-bar-top");
    var countLabel = el("span", "outline-count");
    countLabel.innerHTML = '<svg viewBox="0 0 16 16"><path d="M3 4h10M5 8h8M7 12h6"/></svg><span></span>';
    countLabel.lastChild.textContent = outline.length + " 节";
    barTop.appendChild(countLabel);
    if (hasCollapsible) {
      var allBtn = el("button", "outline-all", anyExpanded ? "全部收起" : "全部展开");
      allBtn.setAttribute("type", "button");
      allBtn.setAttribute("data-action", anyExpanded ? "collapse" : "expand");
      barTop.appendChild(allBtn);
    }
    bar.appendChild(barTop);
    var prog = el("div", "outline-progress");
    var progFill = document.createElement("i");
    prog.appendChild(progFill);
    bar.appendChild(prog);
    outlineEl.appendChild(bar);

    var activeSrc = typeof state.active === "number" ? state.active : -1;
    var activeIdx = outlineActiveIndex(outline, activeSrc);

    var list = el("div", "outline-list");
    var collapseFloor = 99;
    for (var i = 0; i < outline.length; i++) {
      var h = outline[i];
      if (h.level > collapseFloor) continue;
      collapseFloor = 99;

      var hasChildren = subCounts[i] > 0;
      var isCollapsed = hasChildren && !!collapsedOutline[keys[i]];
      if (isCollapsed) collapseFloor = h.level;
      var hasActiveChild = isCollapsed && activeIdx > i && activeIdx <= i + subCounts[i];
      var depth = Math.min(5, Math.max(0, h.level - minLevel));

      var row = el(
        "div",
        "outline-row lv" + h.level
          + (i === activeIdx ? " is-active" : "")
          + (isCollapsed ? " is-collapsed" : "")
          + (hasActiveChild ? " has-active-child" : "")
      );
      row.setAttribute("data-line", String(h.line));
      row.setAttribute("data-key", keys[i]);
      row.setAttribute("data-idx", String(i));
      row.setAttribute("data-sub", String(subCounts[i]));
      row.setAttribute("data-depth", String(depth));
      row.style.setProperty("--od", String(depth));

      if (hasChildren) {
        var tog = el("button", "outline-toggle");
        tog.setAttribute("type", "button");
        tog.setAttribute("aria-label", isCollapsed ? "展开子标题" : "收起子标题");
        tog.innerHTML = '<svg viewBox="0 0 16 16" width="11" height="11" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 6l3.5 4 3.5-4"/></svg>';
        row.appendChild(tog);
      } else {
        row.appendChild(el("span", "outline-dot"));
      }

      var b = el("button", "outline-item lv" + h.level);
      b.setAttribute("type", "button");
      b.setAttribute("data-line", String(h.line));
      b.title = "H" + h.level + " · " + h.text;
      b.appendChild(el("span", "outline-text", h.text));
      if (isCollapsed) {
        b.appendChild(el("span", "outline-folded-badge", "+" + subCounts[i]));
      }
      row.appendChild(b);
      list.appendChild(row);
    }
    outlineEl.appendChild(list);
    updateOutlineProgress(activeSrc);
  }

  function updateOutlineProgress(srcNo) {
    var fill = outlineEl.querySelector(".outline-progress i");
    if (!fill || !state.view || !state.view.lines) return;
    var total = Math.max(1, state.view.lines.length - 1);
    var cur = Math.max(0, typeof srcNo === "number" ? srcNo : (state.active >= 0 ? state.active : 0));
    fill.style.width = Math.min(100, Math.round((cur / total) * 100)) + "%";
  }

  function syncActiveOutline(srcOverride) {
    if (!lastOutlineView || !lastOutlineView.outline || !lastOutlineView.outline.length) return;
    var src = typeof srcOverride === "number" ? srcOverride : (typeof state.active === "number" ? state.active : -1);
    updateOutlineProgress(src);
    var activeIdx = outlineActiveIndex(lastOutlineView.outline, src);
    var rows = outlineEl.querySelectorAll(".outline-row");
    var activeRow = null;
    for (var i = 0; i < rows.length; i++) {
      var r = rows[i];
      var idx = parseInt(r.getAttribute("data-idx"), 10);
      var sub = parseInt(r.getAttribute("data-sub"), 10) || 0;
      var isAct = idx === activeIdx;
      var isParent = r.classList.contains("is-collapsed") && activeIdx > idx && activeIdx <= idx + sub;
      r.classList.toggle("is-active", isAct);
      r.classList.toggle("has-active-child", isParent);
      if (isAct || isParent) activeRow = r;
    }
    var panel = document.getElementById("panel-outline");
    if (activeRow && panel && panel.classList.contains("is-on") && activeRow.scrollIntoView) {
      var pr = panel.getBoundingClientRect();
      var rr = activeRow.getBoundingClientRect();
      if (rr.top < pr.top + 36 || rr.bottom > pr.bottom - 12) {
        activeRow.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "nearest" });
      }
    }
  }

  // ----- caret -----
  //
  // Positions are addressed as (line index among #write children, character
  // column). Using the child index rather than the data-n attribute keeps the
  // mapping valid while the DOM is being restructured locally.

  function isUiNode(node) {
    var n = node;
    if (n && n.nodeType !== 1) n = n.parentElement;
    return !!(n && n.closest && n.closest('[data-ui="1"]'));
  }

  /// Chinese keyboards emit U+FF40 (fullwidth grave) for the backtick key, which
  /// Markdown does not treat as a code delimiter. Typing converts it in
  /// beforeinput; this handles pasted text, where a pair means "code span".
  function normalizeTicks(s) {
    if (!s || s.indexOf("\uFF40") < 0) return s;
    var count = s.split("\uFF40").length - 1;
    return count >= 2 ? s.split("\uFF40").join("\u0060") : s;
  }

  function rowText(row) {
    if (!row) return "";
    if (!row.querySelector || !row.querySelector('[data-ui="1"]')) {
      return normalizeTicks((row.textContent || "").replace(/\n/g, ""));
    }
    var s = "";
    var walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT, null);
    while (walker.nextNode()) {
      var t = walker.currentNode;
      if (!isUiNode(t)) s += t.nodeValue;
    }
    return normalizeTicks(s.replace(/\n/g, ""));
  }

  function rowOf(node) {
    if (isUiNode(node)) return null;
    var n = node;
    if (n && n.nodeType !== 1) n = n.parentElement;
    while (n && n !== write) {
      if (n.classList && n.classList.contains("md-line")) return n;
      n = n.parentElement;
    }
    return null;
  }

  /// A row's position among the *line* children of the editor.
  ///
  /// The leading and trailing spacers of a virtual window stand for thousands of
  /// lines but are not lines themselves, so they are skipped. `srcLine`,
  /// `lineRow`, `setCaret` and `rebuildLineMap` all speak this same ordinal
  /// space; the old absolute `children` index made the caret land one line low
  /// once the window had scrolled past the top of a long document.
  function lineIndex(row) {
    var nodes = write.children;
    var idx = 0;
    for (var i = 0; i < nodes.length; i++) {
      var ch = nodes[i];
      if (ch === row) return idx;
      if (ch.getAttribute && ch.getAttribute("data-spacer")) continue;
      idx += 1;
    }
    return -1;
  }

  function lineRow(n) {
    var win = state.window;
    if (!win) return write.children[n] || null;
    return write.children[(win.start > 0 ? 1 : 0) + n] || null;
  }

  // A table block renders as ONE child but spans several source lines, so DOM
  // indices and source line numbers diverge after the first table. Every value
  // that crosses the API boundary goes through these two helpers.

  function rebuildLineMap() {
    var map = [];
    var src = state.window ? state.window.start : 0;
    var domIndex = 0;
    for (var i = 0; i < write.children.length; i++) {
      var child = write.children[i];
      if (child.getAttribute && child.getAttribute("data-spacer")) continue;
      map.push(src);
      domIndex += 1;
      var isShell = child.classList && (child.classList.contains("md-table-shell") || child.classList.contains("md-render"));
      if (isShell && child.getAttribute("data-end") !== null) {
        var end = parseInt(child.getAttribute("data-end"), 10);
        src = isNaN(end) ? src + 1 : end + 1;
      } else {
        src += 1;
      }
    }
    state.domToSrc = map;
  }

  function srcLine(domIndex) {
    var map = state.domToSrc || [];
    return map[domIndex] !== undefined ? map[domIndex] : domIndex;
  }

  function domIndexOf(srcLineNo) {
    var map = state.domToSrc || [];
    for (var i = 0; i < map.length; i++) {
      if (map[i] === srcLineNo) return i;
      if (i + 1 < map.length && map[i] < srcLineNo && map[i + 1] > srcLineNo) return i;
    }
    if (map.length && map[map.length - 1] <= srcLineNo) return map.length - 1;
    return Math.max(0, Math.min(write.children.length - 1, srcLineNo));
  }

  function caretPos() {
    var sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return { line: Math.max(0, domIndexOf(state.active)), col: 0 };
    var node = sel.anchorNode;
    var row = rowOf(node);
    if (!row) return { line: Math.max(0, domIndexOf(state.active)), col: 0 };
    var line = lineIndex(row);
    if (line < 0) line = Math.max(0, domIndexOf(state.active));
    var col = 0;
    var walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT, null);
    var found = false;
    while (walker.nextNode()) {
      var t = walker.currentNode;
      if (isUiNode(t)) continue;
      if (t === node) { col += sel.anchorOffset; found = true; break; }
      col += t.nodeValue.length;
    }
    if (!found) col = rowText(row).length;
    return { line: line, col: col };
  }

  /// Move the caret to a source line and repaint so the active-line styling
  /// (hidden markers, row highlight) follows it.
  function jumpTo(srcNo, col, noScroll, smoothScroll) {
    var savedTop = scroller.scrollTop;
    clearTimeout(selectionTimer);
    inFlight = true;
    // the window is computed from state.active, so aim it before painting
    state.active = srcNo;
    api("/api/view", { active: srcNo }).then(function (r) {
      inFlight = false;
      if (!r.view) return;
      paint(r.view);
      var useSmooth = !!smoothScroll && !noScroll && !prefersReducedMotion();
      setCaret(domIndexOf(srcNo), col || 0, noScroll || useSmooth);
      if (noScroll) {
        scroller.scrollTop = savedTop;
      } else if (useSmooth) {
        var targetRow = lineRow(domIndexOf(srcNo));
        if (targetRow) {
          targetRow.scrollIntoView({ behavior: "smooth", block: "center" });
          targetRow.classList.remove("is-jump-flash");
          void targetRow.offsetWidth;
          targetRow.classList.add("is-jump-flash");
          setTimeout(function () { targetRow.classList.remove("is-jump-flash"); }, 820);
        }
      } else if (state.window) {
        // the window was just rebuilt around the target: bring it into view
        var row = lineRow(domIndexOf(srcNo));
        if (row) row.scrollIntoView({ block: "center" });
      }
    }).catch(function () {
      inFlight = false;
    });
  }

  // ----- scroll-driven re-windowing for large documents -----

  var windowScrollTimer = 0;
  var windowingBusy = false;

  function sourceLineAtScroll() {
    var win = state.window;
    if (!win) return null;
    var rowH = state.rowHeight || 30;
    var offset = scroller.scrollTop - (win.start > 0 ? win.start * rowH : 0);
    var rel = Math.floor(offset / rowH);
    return Math.max(0, Math.min(win.total - 1, win.start + rel));
  }

  function maybeRewindow() {
    var win = state.window;
    if (!win || windowingBusy || state.table || inFlight || composing) return;
    var near = sourceLineAtScroll();
    if (near === null) return;
    var margin = 60;
    if (near > win.start + margin && near < win.end - margin) return;
    windowingBusy = true;
    var myEpoch = docEpoch;
    var mySeq = editSeq;
    var anchor = Math.max(0, Math.min(win.total - 1, near));
    api("/api/view", { active: anchor }).then(function (r) {
      windowingBusy = false;
      if (myEpoch !== docEpoch || mySeq !== editSeq || inFlight || state.table || composing) return;
      if (!r || !r.view) return;
      var keep = scroller.scrollTop;
      state.active = anchor;
      paint(r.view);
      scroller.scrollTop = keep;
    }).catch(function () {
      windowingBusy = false;
    });
  }

  var outlineScrollTimer = 0;
  scroller.addEventListener("scroll", function () {
    clearTimeout(outlineScrollTimer);
    outlineScrollTimer = setTimeout(function () {
      var rows = write.children;
      var topY = scroller.getBoundingClientRect().top + 24;
      for (var i = 0; i < rows.length; i++) {
        var node = rows[i];
        if (!node.getBoundingClientRect || (node.getAttribute && node.getAttribute("data-spacer"))) continue;
        if (node.getBoundingClientRect().bottom >= topY) {
          syncActiveOutline(srcLine(lineIndex(node)));
          break;
        }
      }
    }, 120);
    if (!state.window) return;
    clearTimeout(windowScrollTimer);
    windowScrollTimer = setTimeout(maybeRewindow, 90);
  }, { passive: true });

  function setCaret(line, col, noScroll) {
    var row = lineRow(line);
    if (!row) return;
    setTimeout(refreshInlineMarkers, 0);
    setTimeout(applyTypewriter, 0);
    var walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT, null);
    var remaining = Math.max(0, col);
    var target = null;
    var offset = 0;
    while (walker.nextNode()) {
      var t = walker.currentNode;
      if (isUiNode(t)) continue;
      var len = t.nodeValue.length;
      if (remaining <= len) { target = t; offset = remaining; break; }
      remaining -= len;
    }
    var rng = document.createRange();
    if (target) {
      rng.setStart(target, offset);
    } else if ((row.textContent || "").trim() === "") {
      // Empty lines contain <br>; placing the caret before <br> (offset 0)
      // avoids Blink/Android WebView rendering the caret at the far right.
      rng.setStart(row, 0);
    } else {
      rng.selectNodeContents(row);
      rng.collapse(false);
    }
    rng.collapse(true);
    var sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(rng);
    // state.active is a *source* line everywhere else (paint anchor, outline,
    // windowing), so convert here instead of storing the DOM ordinal.
    state.active = srcLine(line);
    lastActive = state.active;
    syncActiveOutline(state.active);
    if (!noScroll) {
      row.scrollIntoView({ block: state.typewriter ? "center" : "nearest" });
    }
    if (document.activeElement !== write) write.focus({ preventScroll: true });
  }

  // ----- model read-back -----

  function lineTextFallback(idx) {
    if (state.docLines && state.docLines[idx] !== undefined) return state.docLines[idx];
    var v = state.view;
    if (v && v.lines && v.lines[idx] && !v.lines[idx].unknown) {
      return v.lines[idx].runs.map(function (r) { return r.t; }).join("");
    }
    return "";
  }

  function readText() {
    var out = [];
    var view = state.view;
    var win = state.window;
    var total = win ? win.total : (view && view.lines ? view.lines.length : 0);
    if (win) {
      // lines above the window were never rendered: read from authoritative full docLines
      for (var h = 0; h < win.start && h < total; h++) {
        out.push(lineTextFallback(h));
      }
    }
    for (var i = 0; i < write.children.length; i++) {
      var child = write.children[i];
      if (child.getAttribute && child.getAttribute("data-spacer")) continue;
      if (child.classList && child.classList.contains("md-table-shell")) {
        var key = child.getAttribute("data-start");
        var cached = (state.tableLines && state.tableLines[key]) || [];
        for (var k = 0; k < cached.length; k++) out.push(cached[k]);
        continue;
      }
      if (child.classList && child.classList.contains("md-render")) {
        var rkey = child.getAttribute("data-start");
        var rlines = (state.blockLines && state.blockLines[rkey]) || [];
        for (var r = 0; r < rlines.length; r++) out.push(rlines[r]);
        continue;
      }
      out.push(rowText(child));
    }
    if (win) {
      // and the lines below it likewise, slicing from the tail of authoritative docLines
      var tailCount = Math.max(0, total - win.end);
      var dl = state.docLines || [];
      var tailStart = Math.max(0, dl.length - tailCount);
      for (var t = 0; t < tailCount; t++) {
        out.push(dl.length ? (dl[tailStart + t] || "") : lineTextFallback(win.end + t));
      }
    }
    return out.join("\n");
  }

  // ----- inline formatting (Ctrl+B / Ctrl+I / ...) -----
  //
  // contenteditable's own execCommand('bold') inserts <b>, which the model never
  // sees: the next repaint drops it. Formatting therefore edits the *markdown*
  // and goes through the same submit path as typing.

  /// Character offset of (node, offset) inside root, counting text nodes only.
  function charOffsetIn(root, node, offset) {
    if (!root || !node || !root.contains(node)) return 0;
    try {
      var max = node.nodeType === 3 ? (node.nodeValue ? node.nodeValue.length : 0) : node.childNodes.length;
      var clamped = Math.max(0, Math.min(offset || 0, max));
      var r = document.createRange();
      r.setStart(root, 0);
      r.setEnd(node, clamped);
      return r.toString().length;
    } catch (e) {
      return 0;
    }
  }

  /// Selection as global character offsets in the source text, or null when the
  /// selection touches a table shell or leaves the editor.
  function selectionRange() {
    var sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return null;
    var r = sel.getRangeAt(0);
    if (!write.contains(r.startContainer) || !write.contains(r.endContainer)) return null;
    var starts = [];
    var total = 0;
    var win = state.window;
    var view = state.view;
    for (var i = 0; i < write.children.length; i++) {
      var ch = write.children[i];
      if (ch.getAttribute && ch.getAttribute("data-spacer")) {
        // The leading spacer stands for every line above the window. Measure
        // them from the payload — the same source readText() falls back to — so
        // the offsets stay aligned with the text we hand to the engine.
        if (i === 0 && win && win.start > 0) {
          for (var h = 0; h < win.start; h++) {
            total += lineTextFallback(h).length + 1;
          }
        }
        continue;
      }
      starts.push(total);
      if (ch.classList && ch.classList.contains("md-table-shell")) {
        // Tables occupy several source lines but one DOM node; measure them by
        // their cached source text so offsets stay aligned with readText().
        var key = ch.getAttribute("data-start");
        var cached = (state.tableLines && state.tableLines[key]) || [];
        total += cached.join("\n").length + 1;
      } else if (ch.classList && ch.classList.contains("md-render")) {
        var rkey = ch.getAttribute("data-start");
        var rlines = (state.blockLines && state.blockLines[rkey]) || [];
        total += rlines.join("\n").length + 1;
      } else {
        total += rowText(ch).length + 1;
      }
    }
    var rowA = rowOf(r.startContainer);
    var rowB = rowOf(r.endContainer);
    if (!rowA || !rowB) return null;
    // A selection inside a table cell is handled by toggleCellWrap().
    if (rowA.classList.contains("md-table-shell") || rowB.classList.contains("md-table-shell")) return null;
    if (rowA.classList.contains("md-render") || rowB.classList.contains("md-render")) return null;
    var ia = lineIndex(rowA);
    var ib = lineIndex(rowB);
    if (ia < 0 || ib < 0) return null;
    var a = starts[ia] + charOffsetIn(rowA, r.startContainer, r.startOffset);
    var b = starts[ib] + charOffsetIn(rowB, r.endContainer, r.endOffset);
    return { start: Math.min(a, b), end: Math.max(a, b) };
  }

  /// Source (line, col) for a global character offset.
  function offsetToPos(text, off) {
    var line = 0;
    var col = 0;
    for (var i = 0; i < off && i < text.length; i++) {
      if (text.charCodeAt(i) === 10) { line += 1; col = 0; } else { col += 1; }
    }
    return { line: line, col: col };
  }

  /// Send a whole-document edit and put the caret back.
  function submitText(text, caret) {
    setDocLinesFromText(text);
    var my = ++editSeq;
    inFlight = true;
    waiting = false;
    var savedTop = scroller.scrollTop;
    // big documents: ask for the visible window only, and splice the answer
    var win = state.view && state.view.lines ? computeWindow(state.view, caret.line) : null;
    var body = { text: text, active: caret.line };
    if (win) {
      body.from = win.start;
      body.to = win.end;
    }
    return api("/api/edit", body).then(function (r) {
      inFlight = false;
      if (my !== editSeq) {
        if (waiting) flushTyping();
        return r;
      }
      if (r.error) {
        setConn(false);
        if (waiting) flushTyping();
        return r;
      }
      if (r.view && r.view.windowed) {
        mergeViewWindow(r.view);
        paint(state.view);
        scheduleOutlineRefresh();
      } else {
        paint(r.view);
      }
      paintMeta(r.view, r.state);
      setCaret(domIndexOf(caret.line), caret.col, caret.noScroll);
      if (caret.noScroll) scroller.scrollTop = savedTop;
      if (waiting) flushTyping();
      return r;
    }).catch(function (e) {
      inFlight = false;
      if (waiting) flushTyping();
      throw e;
    });
  }

  /// Toggle a symmetric markdown delimiter around the selection.
  function toggleWrap(marker) {
    var cell = document.activeElement;
    if (cell && insideTable(cell) && cell.getAttribute("data-r") !== null) {
      toggleCellWrap(cell, marker);
      return true;
    }
    var off = selectionRange();
    if (!off) return false;
    var text = readText();
    var m = marker;
    var sel = text.slice(off.start, off.end);

    // Trimming marker characters off the edges makes the operation idempotent
    // even when the selection only partially covers an existing marker run.
    var ch = m[0];
    while (off.start < off.end && text[off.start] === ch) off.start += 1;
    while (off.end > off.start && text[off.end - 1] === ch) off.end -= 1;

    // Multi-line selections: wrap each line separately (markers do not span lines).
    if (text.slice(off.start, off.end).indexOf("\n") >= 0) {
      var parts = text.slice(off.start, off.end).split("\n");
      var wrapped = parts.map(function (p) { return p.length ? m + p + m : p; }).join("\n");
      var tm = text.slice(0, off.start) + wrapped + text.slice(off.end);
      submitText(tm, offsetToPos(tm, off.start + wrapped.length));
      return true;
    }

    sel = text.slice(off.start, off.end);

    // 1) selection already wrapped from the inside: **x** selected as a whole
    if (sel.length >= 2 * m.length && sel.slice(0, m.length) === m && sel.slice(sel.length - m.length) === m) {
      var inner = sel.slice(m.length, sel.length - m.length);
      var t1 = text.slice(0, off.start) + inner + text.slice(off.end);
      submitText(t1, offsetToPos(t1, off.start + inner.length));
      return true;
    }
    // 2) markers sit just outside the selection
    if (off.start >= m.length && text.slice(off.start - m.length, off.start) === m &&
        text.slice(off.end, off.end + m.length) === m) {
      var t2 = text.slice(0, off.start - m.length) + text.slice(off.start, off.end) + text.slice(off.end + m.length);
      submitText(t2, offsetToPos(t2, off.end - m.length));
      return true;
    }
    // 3) empty selection: insert a pair and sit in the middle
    if (off.start === off.end) {
      var t3 = text.slice(0, off.start) + m + m + text.slice(off.start);
      submitText(t3, offsetToPos(t3, off.start + m.length));
      return true;
    }
    // 4) wrap
    var t4 = text.slice(0, off.start) + m + sel + m + text.slice(off.end);
    submitText(t4, offsetToPos(t4, off.end + 2 * m.length));
    return true;
  }

  /// Same operation inside a table cell (cells are edited in place, not by the
  /// whole-document pipeline).
  function toggleCellWrap(cell, marker) {
    var sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return;
    var r = sel.getRangeAt(0);
    if (!cell.contains(r.startContainer) || !cell.contains(r.endContainer)) return;
    var a = charOffsetIn(cell, r.startContainer, r.startOffset);
    var b = charOffsetIn(cell, r.endContainer, r.endOffset);
    var start = Math.min(a, b);
    var end = Math.max(a, b);
    var text = cell.textContent || "";
    var m = marker;
    var selText = text.slice(start, end);
    var next;
    var caret;

    if (selText.length >= 2 * m.length && selText.slice(0, m.length) === m && selText.slice(selText.length - m.length) === m) {
      var inner = selText.slice(m.length, selText.length - m.length);
      next = text.slice(0, start) + inner + text.slice(end);
      caret = start + inner.length;
    } else if (start >= m.length && text.slice(start - m.length, start) === m && text.slice(end, end + m.length) === m) {
      next = text.slice(0, start - m.length) + text.slice(start, end) + text.slice(end + m.length);
      caret = end - m.length;
    } else if (start === end) {
      next = text.slice(0, start) + m + m + text.slice(start);
      caret = start + m.length;
    } else {
      next = text.slice(0, start) + m + selText + m + text.slice(end);
      caret = end + 2 * m.length;
    }
    cell.textContent = next;
    setCellCaret(cell, caret);
    refreshCellRuns(cell, true).then(function () {
      if (document.activeElement === cell) setCellCaret(cell, caret);
    });
  }

  /// Caret placement by character offset inside a cell.
  function setCellCaret(cell, offset) {
    var walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT, null);
    var remaining = Math.max(0, offset);
    var target = null;
    var at = 0;
    while (walker.nextNode()) {
      var t = walker.currentNode;
      if (remaining <= t.nodeValue.length) { target = t; at = remaining; break; }
      remaining -= t.nodeValue.length;
    }
    var rng = document.createRange();
    if (target) rng.setStart(target, at);
    else { rng.selectNodeContents(cell); rng.collapse(false); }
    rng.collapse(true);
    var s = window.getSelection();
    s.removeAllRanges();
    s.addRange(rng);
  }

  // ----- block & line commands -----
  //
  // Everything here edits markdown text through submitText, so each operation is
  // undoable and survives a repaint.

  var TICK = "\u0060";
  var FENCE_RE = new RegExp("^[ \\t]*(?:" + TICK + "{3}|~~~)");

  /// Source line range covered by the selection (null inside a table).
  function srcRange() {
    var sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return null;
    var r = sel.getRangeAt(0);
    var a = rowOf(r.startContainer);
    var b = rowOf(r.endContainer);
    if (!a || !b) return null;
    var ia = srcLine(lineIndex(a));
    var ib = srcLine(lineIndex(b));
    return { first: Math.min(ia, ib), last: Math.max(ia, ib) };
  }

  function currentSrcPos() {
    var p = caretPos();
    return { line: srcLine(p.line), col: p.col };
  }

  /// Rewrite every selected line, then submit with the caret preserved.
  function mapLines(fn, caretDelta) {
    var r = srcRange();
    if (!r) return false;
    var pos = currentSrcPos();
    var lines = readText().split("\n");
    for (var i = r.first; i <= r.last && i < lines.length; i++) {
      lines[i] = fn(lines[i], i);
    }
    var next = lines.join("\n");
    var caret = { line: Math.max(0, pos.line + (caretDelta || 0)), col: pos.col };
    submitText(next, caret);
    return true;
  }

  function stripHeading(body) {
    return body.replace(new RegExp("^#{1,6}[ \\t]+"), "");
  }

  function setHeading(level) {
    mapLines(function (line) {
      var m = /^([ \t]*)(.*)$/.exec(line);
      var indent = m[1];
      var body = m[2];
      var cur = new RegExp("^(#{1,6})[ \\t]+").exec(body);
      if (level === 0) return indent + stripHeading(body);
      if (cur && cur[1].length === level) return indent + stripHeading(body);   // toggle off
      return indent + new Array(level + 1).join("#") + " " + stripHeading(body);
    });
  }

  function toggleQuote() {
    mapLines(function (line) {
      var m = /^([ \t]*)(.*)$/.exec(line);
      if (/^>[ \t]?/.test(m[2])) return m[1] + m[2].replace(/^>[ \t]?/, "");
      return m[1] + "> " + m[2];
    });
  }

  function toggleList(kind) {
    var marker = kind === "bullet" ? "- " : kind === "ordered" ? "1. " : "- [ ] ";
    mapLines(function (line) {
      var m = /^([ \t]*)([-*+][ \t]+(?:\[[ xX]\][ \t]+)?|\d+[.)][ \t]+)?(.*)$/.exec(line);
      var indent = m[1] || "";
      var existing = m[2] || "";
      var body = m[3] || "";
      var isTask = /\[[ xX]\]/.test(existing);
      var isOrdered = /^\d/.test(existing);
      var sameKind = existing && (
        (kind === "task" && isTask) ||
        (kind === "ordered" && isOrdered && !isTask) ||
        (kind === "bullet" && existing && !isTask && !isOrdered)
      );
      if (sameKind) return indent + body;
      return indent + marker + body;
    });
  }

  function toggleFence() {
    var r = srcRange();
    if (!r) return false;
    var pos = currentSrcPos();
    var lines = readText().split("\n");
    var fences = [];
    for (var i = 0; i < lines.length; i++) {
      if (FENCE_RE.test(lines[i])) fences.push(i);
    }
    for (var k = 0; k + 1 < fences.length; k += 2) {
      if (fences[k] < r.first && fences[k + 1] > r.last) {
        lines.splice(fences[k + 1], 1);
        lines.splice(fences[k], 1);
        submitText(lines.join("\n"), { line: Math.max(0, pos.line - 1), col: pos.col });
        return true;
      }
    }
    lines.splice(r.first, 0, TICK + TICK + TICK);
    lines.splice(r.last + 2, 0, TICK + TICK + TICK);
    submitText(lines.join("\n"), { line: pos.line + 1, col: pos.col });
    return true;
  }

  function insertLink() {
    var off = selectionRange();
    if (!off) return false;
    var text = readText();
    var label = text.slice(off.start, off.end) || "链接文字";
    var next = text.slice(0, off.start) + "[" + label + "](https://)" + text.slice(off.end);
    var caret = off.start + 1 + label.length + 2;
    submitText(next, offsetToPos(next, caret));
    return true;
  }

  function moveLines(dir) {
    var r = srcRange();
    if (!r) return false;
    var pos = currentSrcPos();
    var lines = readText().split("\n");
    if (dir < 0 && r.first === 0) return false;
    if (dir > 0 && r.last >= lines.length - 1) return false;
    var block = lines.slice(r.first, r.last + 1);
    lines.splice(r.first, block.length);
    var at = dir < 0 ? r.first - 1 : r.first + 1;
    lines.splice.apply(lines, [at, 0].concat(block));
    submitText(lines.join("\n"), { line: pos.line + dir, col: pos.col });
    return true;
  }

  function duplicateLines() {
    var r = srcRange();
    if (!r) return false;
    var pos = currentSrcPos();
    var lines = readText().split("\n");
    var block = lines.slice(r.first, r.last + 1);
    lines.splice.apply(lines, [r.last + 1, 0].concat(block));
    submitText(lines.join("\n"), { line: pos.line + block.length, col: pos.col });
    return true;
  }

  function deleteLines() {
    var r = srcRange();
    if (!r) return false;
    var pos = currentSrcPos();
    var lines = readText().split("\n");
    lines.splice(r.first, r.last - r.first + 1);
    if (!lines.length) lines.push("");
    submitText(lines.join("\n"), { line: Math.min(r.first, lines.length - 1), col: 0 });
    return true;
  }

  function saveAs() {
    var current = state.meta && state.meta.path ? state.meta.path : "";
    var suggestedName = current ? baseName(current) : (defaultExportStem() + ".md");
    var startDir = current ? folderOf(current) : (state.folder || "");
    pickNativeDialog(
      "/api/dialog/save-file",
      { dir: startDir, defaultName: suggestedName, kind: "md" },
      { title: "另存为", label: "保存路径", value: current || suggestedName, placeholder: "note.md", confirmLabel: "保存" }
    ).then(function (target) {
      if (!target) return;
      api("/api/save", { path: target }).then(function (r) {
        if (r.error) { alert("保存失败：" + r.error); return; }
        paintMeta(state.view, r.state);
      });
    });
  }

  function findNext(dir) {
    var q = qInput.value;
    if (!q) { openPanel("search"); qInput.focus(); return; }
    var body = {
      q: q,
      case: document.getElementById("opt-case").checked,
      word: document.getElementById("opt-word").checked,
      regex: document.getElementById("opt-regex").checked
    };
    api("/api/search", body).then(function (r) {
      if (!r.hits || !r.hits.length) return;
      var cur = currentSrcPos().line;
      var hit = null;
      if (dir > 0) {
        for (var i = 0; i < r.hits.length; i++) if (r.hits[i].line > cur) { hit = r.hits[i]; break; }
        if (!hit) hit = r.hits[0];
      } else {
        for (var j = r.hits.length - 1; j >= 0; j--) if (r.hits[j].line < cur) { hit = r.hits[j]; break; }
        if (!hit) hit = r.hits[r.hits.length - 1];
      }
      jumpTo(hit.line, hit.col);
    });
  }

  function openReplace() {
    openPanel("search");
    document.getElementById("replace-with").focus();
  }

  // ----- command table & key bindings -----
  //
  // Every shortcut is a named command with an editable accelerator. The mapping
  // lives in the Rust keymap (persisted per user); this table only owns labels
  // and behaviour.

  var COMMANDS = [
    { id: "save", label: "保存", group: "文件" },
    { id: "saveAs", label: "另存为", group: "文件" },
    { id: "open", label: "打开文件", group: "文件" },
    { id: "exportHtml", label: "导出 HTML", group: "文件" },
    { id: "undo", label: "撤销", group: "编辑" },
    { id: "redo", label: "重做", group: "编辑" },
    { id: "find", label: "查找", group: "编辑" },
    { id: "replace", label: "替换", group: "编辑" },
    { id: "findNext", label: "下一个匹配", group: "编辑" },
    { id: "findPrev", label: "上一个匹配", group: "编辑" },
    { id: "quickOpen", label: "快速打开", group: "文件" },
    { id: "toggleSource", label: "源码模式", group: "视图" },
    { id: "focusMode", label: "专注模式", group: "视图" },
    { id: "readonlyMode", label: "只读模式", group: "视图" },
    { id: "toggleSidebar", label: "折叠侧栏", group: "视图" },
    { id: "bold", label: "粗体", group: "行内" },
    { id: "italic", label: "斜体", group: "行内" },
    { id: "strike", label: "删除线", group: "行内" },
    { id: "highlight", label: "高亮", group: "行内" },
    { id: "inlineCode", label: "行内代码", group: "行内" },
    { id: "math", label: "行内公式", group: "行内" },
    { id: "link", label: "链接", group: "行内" },
    { id: "h1", label: "一级标题", group: "块" },
    { id: "h2", label: "二级标题", group: "块" },
    { id: "h3", label: "三级标题", group: "块" },
    { id: "h4", label: "四级标题", group: "块" },
    { id: "h5", label: "五级标题", group: "块" },
    { id: "h6", label: "六级标题", group: "块" },
    { id: "paragraph", label: "正文段落", group: "块" },
    { id: "quote", label: "引用", group: "块" },
    { id: "fence", label: "代码块", group: "块" },
    { id: "bullet", label: "无序列表", group: "块" },
    { id: "ordered", label: "有序列表", group: "块" },
    { id: "task", label: "任务列表", group: "块" },
    { id: "moveUp", label: "上移当前行", group: "行" },
    { id: "moveDown", label: "下移当前行", group: "行" },
    { id: "duplicateLine", label: "复制当前行", group: "行" },
    { id: "deleteLine", label: "删除当前行", group: "行" }
  ];

  var COMMAND_FN = {
    save: function () { save(); },
    saveAs: function () { saveAs(); },
    open: function () { openFile(); },
    exportHtml: function () { exportHtml(); },
    undo: function () { undo(); },
    redo: function () { redo(); },
    find: function () { openPanel("search"); qInput.focus(); qInput.select(); },
    replace: function () { openReplace(); },
    findNext: function () { findNext(1); },
    findPrev: function () { findNext(-1); },
    quickOpen: function () { openQuick(); },
    toggleSource: function () { toggleSource(); },
    focusMode: function () { toggleFocusMode(); },
    readonlyMode: function () { toggleReadonly(); },
    toggleSidebar: function () {
      toggleSidebar();
    },
    bold: function () { toggleWrap("**"); },
    italic: function () { toggleWrap("*"); },
    strike: function () { toggleWrap("~~"); },
    highlight: function () { toggleWrap("=="); },
    inlineCode: function () { toggleWrap(TICK); },
    math: function () { toggleWrap("$"); },
    link: function () { insertLink(); },
    h1: function () { setHeading(1); },
    h2: function () { setHeading(2); },
    h3: function () { setHeading(3); },
    h4: function () { setHeading(4); },
    h5: function () { setHeading(5); },
    h6: function () { setHeading(6); },
    paragraph: function () { setHeading(0); },
    quote: function () { toggleQuote(); },
    fence: function () { toggleFence(); },
    bullet: function () { toggleList("bullet"); },
    ordered: function () { toggleList("ordered"); },
    task: function () { toggleList("task"); },
    moveUp: function () { moveLines(-1); },
    moveDown: function () { moveLines(1); },
    duplicateLine: function () { duplicateLines(); },
    deleteLine: function () { deleteLines(); }
  };

  var CODE_KEYS = {
    Backquote: TICK, Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]",
    Backslash: "\\", Semicolon: ";", Quote: "'", Comma: ",", Period: ".", Slash: "/"
  };

  /// Stable key name: layout-independent for punctuation/digits/letters.
  function keyNameOf(ev) {
    var code = ev.code || "";
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-2])$/.test(code)) return code;
    if (CODE_KEYS[code]) return CODE_KEYS[code];
    if (code === "Space") return "Space";
    return ev.key;
  }

  function accelOf(ev) {
    var parts = [];
    if (ev.ctrlKey || ev.metaKey) parts.push("Ctrl");
    if (ev.altKey) parts.push("Alt");
    if (ev.shiftKey) parts.push("Shift");
    parts.push(keyNameOf(ev));
    return parts.join("+");
  }

  function rebuildKeyIndex() {
    state.accelToCmd = {};
    var map = state.keymap || {};
    for (var id in map) {
      if (!Object.prototype.hasOwnProperty.call(map, id)) continue;
      var acc = map[id];
      if (acc) state.accelToCmd[acc] = id;
    }
  }

  // Test hook (only with ?e2e=1) so automated checks can inspect bindings.
  if (window.location.search.indexOf("e2e") >= 0) {
    window.__keymapDebug = function () {
      return { keymap: state.keymap, index: state.accelToCmd, recording: recordingCmd };
    };
    window.__mdrsDebug = { state: state, caretPos: caretPos, refreshInlineMarkers: refreshInlineMarkers, showLineMenu: showLineMenu };
  }

  var READONLY_ALLOWED_CMDS = {
    save: 1, saveAs: 1, open: 1, exportHtml: 1,
    find: 1, findNext: 1, findPrev: 1, quickOpen: 1,
    toggleSource: 1, focusMode: 1, readonlyMode: 1, toggleSidebar: 1
  };

  function runCommand(id) {
    if (state.readonly && !READONLY_ALLOWED_CMDS[id]) {
      if (typeof showToast === "function") showToast("当前为只读模式");
      return;
    }
    var fn = COMMAND_FN[id];
    if (fn) fn();
  }

  var RESERVED_CHORDS = ["Ctrl+B", "Ctrl+I", "Ctrl+U", "Ctrl+Shift+X", "Ctrl+Shift+H"];

  write.addEventListener("keydown", function (ev) {
    if (recordingCmd) return;          // the settings panel owns the keyboard
    var acc = accelOf(ev);
    if (acc === "Ctrl+,") {
      ev.preventDefault();
      ev.stopPropagation();
      toggleSettings();
      return;
    }
    var id = state.accelToCmd && state.accelToCmd[acc];
    if (!id) {
      // Never let the browser inject <b>/<i>/<u> that a repaint would drop.
      if (RESERVED_CHORDS.indexOf(acc) >= 0) {
        ev.preventDefault();
        ev.stopPropagation();
      }
      return;
    }
    ev.preventDefault();
    ev.stopPropagation();
    runCommand(id);
  }, true);


  // ----- sync pipeline -----
  //
  // One request on the wire at a time; the trailing state always wins. Structural
  // edits are applied to the DOM first, so nothing is lost when a keystroke lands
  // while a request is in flight.

  function requestSync() {
    editSeq += 1;
    if (inFlight) {
      waiting = true;
      return;
    }
    flushTyping();
  }

  function flushTyping() {
    if (inFlight) {
      waiting = true;
      return;
    }
    inFlight = true;
    waiting = false;
    var my = editSeq;
    var pos = caretPos();
    var src = srcLine(pos.line);
    var body = readText();
    setDocLinesFromText(body);
    var win = state.view && state.view.lines ? computeWindow(state.view, src) : null;
    var payload = { text: body, active: src };
    if (win) { payload.from = win.start; payload.to = win.end; }
    api("/api/edit", payload).then(function (r) {
      inFlight = false;
      if (my === editSeq && !r.error) {
        if (r.view && r.view.windowed) {
          mergeViewWindow(r.view);
          paint(state.view);
          scheduleOutlineRefresh();
        } else {
          paint(r.view);
        }
        paintMeta(state.view, r.state);
        setCaret(domIndexOf(src), pos.col);
      }
      if (waiting) flushTyping();
    }).catch(function (e) {
      inFlight = false;
      console.warn(e);
      if (waiting) flushTyping();
    });
  }

  // ----- structural edits (DOM first, then sync) -----

  function insertMultiline(str) {
    if (state.readonly) return;
    var pos = caretPos();
    var row = lineRow(pos.line);
    if (!row) return;
    var text = rowText(row);
    var head = text.slice(0, pos.col);
    var tail = text.slice(pos.col);
    var parts = str.split("\n");
    parts[0] = head + parts[0];
    parts[parts.length - 1] = parts[parts.length - 1] + tail;

    if (parts.length === 1) {
      row.textContent = parts[0];
      setCaret(pos.line, head.length + str.length);
    } else {
      var frag = document.createDocumentFragment();
      for (var i = 0; i < parts.length; i++) {
        var r = el("div", "md-line");
        r.textContent = parts[i];
        r.appendChild(document.createElement("br"));
        frag.appendChild(r);
      }
      row.replaceWith(frag);
      rebuildLineMap();
      var lastLine = pos.line + parts.length - 1;
      var col = parts[parts.length - 1].length - tail.length;
      setCaret(lastLine, col);
    }
    requestSync();
  }

  function enterKey() {
    if (state.readonly) return;
    var pos = caretPos();
    var row = lineRow(pos.line);
    if (!row) return;
    var text = rowText(row);
    if (row.classList && row.classList.contains("md-li")) {
      var prefixMatch = /^(\s*(?:[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+))/.exec(text);
      if (prefixMatch && pos.col < prefixMatch[1].length) {
        pos.col = prefixMatch[1].length;
      }
    }
    var head = text.slice(0, pos.col);
    var tail = text.slice(pos.col);

    // An empty list item ends the list instead of continuing it.
    if (/^(\s*)([-*+]|\d+[.)])\s+(\[[ xX]\]\s*)?$/.test(head)) {
      row.textContent = "";
      row.appendChild(document.createElement("br"));
      setCaret(pos.line, 0);
      requestSync();
      return;
    }

    var cont = /^(\s*)([-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+)/.exec(head);
    var marker = "";
    if (cont) {
      var indentPart = cont[1];
      var prefixPart = cont[2];
      var numMatch = /^(\d+)([.)]\s+)$/.exec(prefixPart);
      if (numMatch) {
        marker = indentPart + (parseInt(numMatch[1], 10) + 1) + numMatch[2];
      } else {
        marker = indentPart + prefixPart.replace(/\[[xX]\]/, "[ ]");
      }
    }

    row.textContent = head;
    if (!head) row.appendChild(document.createElement("br"));

    var next = el("div", "md-line");
    next.textContent = marker + tail;
    if (!next.textContent) next.appendChild(document.createElement("br"));
    row.after(next);
    rebuildLineMap();

    setCaret(pos.line + 1, marker.length);
    requestSync();
  }

  // ----- editor interaction -----

  write.addEventListener("compositionstart", function () { composing = true; });
  write.addEventListener("compositionend", function () {
    composing = false;
    requestSync();
  });

  function insideTable(node) {
    return !!(node && node.closest && node.closest(".md-table-shell"));
  }

  write.addEventListener("beforeinput", function (ev) {
    if (state.readonly) { ev.preventDefault(); return; }
    if (ev.isComposing || !ev.data || ev.data.indexOf("\uFF40") < 0) return;
    ev.preventDefault();
    document.execCommand("insertText", false, ev.data.split("\uFF40").join("\u0060"));
  });

  write.addEventListener("input", function (ev) {
    if (state.readonly) return;
    if (typeof tooltipOf === "function" && tooltipOf(ev.target)) return;
    // Cell edits are committed by table navigation, not by the text pipeline.
    if (insideTable(ev.target)) return;
    // IME composition (CJK input) must finish before the model is re-read.
    if (composing) return;
    clearTimeout(selectionTimer);
    requestSync();
  });

  // Table keys are handled in the capture phase so they win over editor keys.
  write.addEventListener("keydown", function (ev) {
    if (!state.table || !insideTable(ev.target)) return;
    onShellKeyDown(ev);
  }, true);

  write.addEventListener("click", function (ev) {
    var tocItem = ev.target.closest && ev.target.closest(".md-toc-item");
    if (tocItem && !state.table) {
      ev.preventDefault();
      var tline = parseInt(tocItem.getAttribute("data-line"), 10);
      if (!isNaN(tline)) jumpTo(tline, 0);
      return;
    }
    var fnRef = ev.target.closest && ev.target.closest(".md-fn-ref");
    if (fnRef && !state.table) {
      var fnId = fnRef.getAttribute("data-fn");
      if (fnId) {
        var defSpan = write.querySelector('.md-fn-def[data-fn="' + fnId.replace(/"/g, '\\"') + '"]');
        var defRow = defSpan && rowOf(defSpan);
        if (defRow) {
          ev.preventDefault();
          jumpTo(srcLine(lineIndex(defRow)), 0);
          return;
        }
      }
    }
    var checkbox = ev.target.closest && ev.target.closest(".md-checkbox");
    if (checkbox && !state.table) {
      if (state.readonly) { if (typeof showToast === "function") showToast("当前为只读模式"); return; }
      var taskRow = rowOf(checkbox);
      if (taskRow) {
        ev.preventDefault();
        ev.stopPropagation();
        var domIdx = lineIndex(taskRow);
        var srcIdx = srcLine(domIdx);
        var lines = readText().split("\n");
        if (lines[srcIdx] !== undefined) {
          lines[srcIdx] = lines[srcIdx].replace(/^([ \t]*[-*+][ \t]+\[)([ xX])(\])/, function (_, a, b, c) {
            return a + (b === " " ? "x" : " ") + c;
          });
          submitText(lines.join("\n"), { line: srcIdx, col: lines[srcIdx].length, noScroll: true });
          return;
        }
      }
    }
    var wikiSpan = ev.target.closest && ev.target.closest(".md-wiki");
    if (wikiSpan && !state.table) {
      var targetNote = (wikiSpan.textContent || "").trim();
      if (targetNote) {
        ev.preventDefault();
        editSeq += 1;
        api("/api/fs/wikilink", { target: targetNote, folder: state.folder || "" }).then(function (r) {
          if (!r || r.error) {
            alert("打开双链笔记失败：" + ((r && r.error) || "未知错误"));
            return;
          }
          if (typeof r.text === "string") setDocLinesFromText(r.text);
          paint(r.view);
          paintMeta(r.view, r.state);
          setCaret(0, 0);
          revealCurrentFile();
        });
        return;
      }
    }
    var linkSpan = ev.target.closest && ev.target.closest(".md-link");
    if (linkSpan && (ev.ctrlKey || ev.metaKey) && !state.table) {
      var curSib = linkSpan.nextElementSibling;
      var urlSpan = null;
      for (var step = 0; step < 3 && curSib; step++) {
        if (curSib.classList && curSib.classList.contains("md-url")) {
          urlSpan = curSib;
          break;
        }
        curSib = curSib.nextElementSibling;
      }
      if (urlSpan) {
        var href = (urlSpan.textContent || "").trim();
        if (/^https?:\/\//i.test(href) || /^mailto:/i.test(href)) {
          ev.preventDefault();
          if (embedMode && nativeBridge && nativeBridge.openExternal && /^https?:\/\//i.test(href)) {
            nativeBridge.openExternal(href);
          } else {
            window.open(href, "_blank", "noopener,noreferrer");
          }
          return;
        }
      }
    }
    var btn = ev.target.closest && ev.target.closest(".md-table-tools .tbtn");
    if (btn) {
      ev.preventDefault();
      return;
    }
    var rich = ev.target.closest && ev.target.closest(".md-render");
    if (rich && !state.table) {
      if (state.readonly) return;
      ev.preventDefault();
      var rs = parseInt(rich.getAttribute("data-start"), 10);
      var re = parseInt(rich.getAttribute("data-end"), 10);
      // Estimate which line inside the block the user clicked based on Y offset
      var rect = rich.getBoundingClientRect();
      var innerLines = Math.max(1, re - rs - 1);
      var ratio = rect.height > 0 ? Math.max(0, Math.min(0.99, (ev.clientY - rect.top) / rect.height)) : 0;
      var targetSrc = re > rs ? rs + 1 + Math.floor(ratio * innerLines) : rs;
      jumpTo(targetSrc, 0, true);
      return;
    }
    if (state.table || state.readonly) return;
    var view = ev.target.closest && ev.target.closest(".md-table-shell.view");
    if (view) {
      ev.preventDefault();
      var start = parseInt(view.getAttribute("data-start"), 10);
      var cellEl = ev.target.closest("[data-r][data-c]");
      var hr = cellEl ? parseInt(cellEl.getAttribute("data-r"), 10) : 0;
      var hc = cellEl ? parseInt(cellEl.getAttribute("data-c"), 10) : 0;
      enterTable(start, hr, hc);
    }
  });

  /// A render block (hr, table, code card) can cover the blank line after it,
  /// so a click there lands in the block and the caret jumps away. Find the row
  /// the pointer is actually over and keep the caret inside it.
  function lineRowAtPoint(y) {
    var rows = write.children;
    var best = null;
    var bestDist = Infinity;
    for (var i = 0; i < rows.length; i++) {
      var node = rows[i];
      if (!node.getBoundingClientRect) continue;
      if (node.getAttribute && node.getAttribute("data-spacer")) continue;
      var r = node.getBoundingClientRect();
      if (y >= r.top && y <= r.bottom) {
        var isEmpty = (node.textContent || "").trim() === "";
        var dist = Math.abs(y - (r.top + r.bottom) / 2);
        if (isEmpty) return node;
        if (dist < bestDist) {
          best = node;
          bestDist = dist;
        }
      }
    }
    return best;
  }

  var pointerY = -1;

  function notePointerY(y) { pointerY = y; }

  document.addEventListener("pointerdown", function (ev) {
    if (!write.contains(ev.target)) { pointerY = -1; return; }
    notePointerY(ev.clientY);
  }, true);

  // Android WebView may only report touch events
  document.addEventListener("touchstart", function (ev) {
    if (!ev.touches || !ev.touches.length) return;
    if (!write.contains(ev.target)) { pointerY = -1; return; }
    notePointerY(ev.touches[0].clientY);
  }, { passive: true, capture: true });

  function isCaretAtEmptyRowStart(sel, row) {
    return sel.isCollapsed && sel.anchorNode === row && sel.anchorOffset === 0;
  }

  document.addEventListener("touchend", function () {
    setTimeout(keepCaretOnTouchedLine, 0);
    setTimeout(keepCaretOnTouchedLine, 80);
    setTimeout(function () { pointerY = -1; }, 400);
  }, true);

  /// After the caret settles, put it back on the line the finger actually hit
  /// when a render block (hr / table / code card) swallowed the tap, or when
  /// Blink placed the caret after <br> on an empty line.
  function keepCaretOnTouchedLine() {
    if (state.table) return;
    var sel = getSelection();
    if (!sel || !sel.rangeCount || !sel.isCollapsed) return;
    if (pointerY >= 0) {
      var row = lineRowAtPoint(pointerY);
      if (row && (row.textContent || "").trim() === "") {
        if (!isCaretAtEmptyRowStart(sel, row)) {
          var rowIdx = lineIndex(row);
          if (rowIdx >= 0) setCaret(rowIdx, 0, true);
        }
        return;
      }
    }
    // Even without a recent pointerY, normalize any caret that landed after <br>
    // on an empty .md-line.
    var node = sel.anchorNode;
    var holder = node && node.nodeType === 3 ? node.parentElement : node;
    var curRow = holder && holder.closest ? holder.closest(".md-line") : null;
    if (curRow && write.contains(curRow) && (curRow.textContent || "").trim() === "" && !isCaretAtEmptyRowStart(sel, curRow)) {
      var curIdx = lineIndex(curRow);
      if (curIdx >= 0) setCaret(curIdx, 0, true);
    }
  }

  document.addEventListener("selectionchange", function () {
    setTimeout(keepCaretOnTouchedLine, 0);
  });

  document.addEventListener("pointerup", function () {
    setTimeout(keepCaretOnTouchedLine, 0);
    setTimeout(keepCaretOnTouchedLine, 80);
    setTimeout(function () { pointerY = -1; }, 400);
  }, true);

  var pendingJump = null;

  write.addEventListener("mousedown", function (ev) {
    if (ev.target.closest && ev.target.closest(".md-checkbox")) {
      ev.preventDefault();
      return;
    }
    if (ev.target.closest && ev.target.closest(".md-table-tools")) ev.preventDefault();
    // Clicking outside the table while editing: remember the target row, because
    // committing repaints the block and the clicked node stops existing.
    if (!state.table) return;
    if (ev.target.closest && ev.target.closest(".md-table-shell")) return;
    var row = ev.target.closest && ev.target.closest(".md-line");
    if (row) pendingJump = srcLine(lineIndex(row));
  }, true);

  function refreshCellRuns(cell, forceActive) {
    var text = cell.textContent || "";
    return api("/api/runs", { text: text }).then(function (r) {
      if (!r || !r.runs || (!forceActive && document.activeElement === cell)) return;
      var frag = document.createDocumentFragment();
      for (var i = 0; i < r.runs.length; i++) {
        var span = document.createElement("span");
        span.className = r.runs[i].c;
        span.textContent = r.runs[i].t;
        frag.appendChild(span);
      }
      cell.replaceChildren(frag);
    });
  }

  write.addEventListener("focusin", function (ev) {
    if (!state.table) return;
    var cell = ev.target && ev.target.closest && ev.target.closest("[data-r][data-c]");
    if (cell && insideTable(cell)) {
      var r = parseInt(cell.getAttribute("data-r"), 10);
      var c = parseInt(cell.getAttribute("data-c"), 10);
      if (!isNaN(r) && !isNaN(c)) {
        state.table.focus = { r: r, c: c };
      }
    }
  });

  write.addEventListener("focusout", function (ev) {
    if (!state.table) return;
    var cell = ev.target;
    var next = ev.relatedTarget;
    var staying = next && next.closest && next.closest(".md-table-shell");
    // Leaving a cell for another one: restore its rendered markup.
    if (cell && cell.getAttribute && cell.getAttribute("data-r") !== null && staying) {
      refreshCellRuns(cell);
      return;
    }
    if (staying) return;
    // Defer so clicks on toolbar buttons inside .md-table-shell settle document.activeElement first.
    setTimeout(function () {
      if (!state.table) return;
      var activeInShell = document.activeElement && document.activeElement.closest && document.activeElement.closest(".md-table-shell");
      if (activeInShell) return;
      commitTable({
        keepCaret: true,
        then: function () {
          if (pendingJump !== null) {
            var target = pendingJump;
            pendingJump = null;
            jumpTo(target, 0);
          }
        }
      });
    }, 0);
  });

  write.addEventListener("keydown", function (ev) {
    if (insideTable(ev.target)) return;
    if (state.readonly) return;

    if (ev.key === "Enter") {
      ev.preventDefault();
      enterKey();
      return;
    }

    if (ev.key === "Backspace" && !ev.ctrlKey && !ev.altKey && !ev.metaKey) {
      var sel = window.getSelection();
      var bp = caretPos();
      var brow = lineRow(bp.line);
      if (sel && sel.isCollapsed && brow && brow.classList && brow.classList.contains("md-li")) {
        var bln = rowText(brow);
        var pm = /^(\s*(?:[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+))(.*)$/.exec(bln);
        if (pm && bp.col <= pm[1].length) {
          ev.preventDefault();
          var bodyOnly = pm[2] || "";
          brow.textContent = bodyOnly;
          if (!bodyOnly) brow.appendChild(document.createElement("br"));
          setCaret(bp.line, 0);
          requestSync();
          return;
        }
      }
    }

    if (ev.key === "Tab") {
      ev.preventDefault();
      var p0 = caretPos();
      var row0 = lineRow(p0.line);
      var ln = rowText(row0);
      var isListRow = row0 && row0.classList && row0.classList.contains("md-li");
      if (ev.shiftKey) {
        if (!row0) return;
        var stripped = ln.replace(/^( {1,2}|\t)/, "");
        if (stripped === ln) return;
        var delta = ln.length - stripped.length;
        row0.textContent = stripped || "";
        if (!stripped) row0.appendChild(document.createElement("br"));
        setCaret(p0.line, Math.max(0, p0.col - delta));
        requestSync();
      } else if (isListRow) {
        // In a list item, Tab always indents the whole item from column 0
        row0.textContent = "  " + ln;
        setCaret(p0.line, p0.col + 2);
        requestSync();
      } else {
        insertMultiline("  ");
      }
    }
  });

  var DEFAULT_PASTE_CFG = {
    showModal: true,
    saveMode: "auto",
    saveDir: "attachment",
    namePattern: "{{fileName}}-{{DATE:YYYYMMDDHHmmss}}",
    linkStyle: "markdown"
  };
  var pasteCfg = Object.assign({}, DEFAULT_PASTE_CFG);
  try {
    var savedPasteRaw = localStorage.getItem("mdrs.pasteImgCfg");
    if (savedPasteRaw) {
      var parsedPaste = JSON.parse(savedPasteRaw);
      if (parsedPaste && typeof parsedPaste === "object") {
        if (typeof parsedPaste.showModal === "boolean") pasteCfg.showModal = parsedPaste.showModal;
        if (["auto", "sub", "vault", "custom"].indexOf(parsedPaste.saveMode) >= 0) pasteCfg.saveMode = parsedPaste.saveMode;
        if (typeof parsedPaste.saveDir === "string") pasteCfg.saveDir = parsedPaste.saveDir;
        if (typeof parsedPaste.namePattern === "string" && parsedPaste.namePattern.trim()) pasteCfg.namePattern = parsedPaste.namePattern;
        if (parsedPaste.linkStyle === "wiki" || parsedPaste.linkStyle === "markdown") pasteCfg.linkStyle = parsedPaste.linkStyle;
      }
    }
  } catch (e) {}
  if (embedMode && pasteCfg.saveMode === "custom") pasteCfg.saveMode = "auto";

  function savePasteCfg() {
    try { localStorage.setItem("mdrs.pasteImgCfg", JSON.stringify(pasteCfg)); } catch (e) {}
  }

  function formatPasteDate(fmt, d) {
    var pad = function (n) { return n < 10 ? ("0" + n) : String(n); };
    var yyyy = String(d.getFullYear());
    var map = {
      YYYY: yyyy,
      YY: yyyy.slice(-2),
      MM: pad(d.getMonth() + 1),
      DD: pad(d.getDate()),
      HH: pad(d.getHours()),
      mm: pad(d.getMinutes()),
      ss: pad(d.getSeconds())
    };
    return String(fmt || "YYYYMMDDHHmmss").replace(/YYYY|YY|MM|DD|HH|mm|ss/g, function (tok) {
      return map[tok] || tok;
    });
  }

  function renderPasteImageName(pattern, originalFileName) {
    var notePath = state.meta && state.meta.path ? state.meta.path : "";
    var noteLeaf = notePath ? baseName(notePath) : "";
    var fileStem = noteLeaf ? noteLeaf.replace(/\.(md|markdown|mdown|txt)$/i, "") : "untitled";
    var dirName = notePath ? baseName(parentOf(notePath)) : (state.folder ? baseName(state.folder) : "notes");
    var origStem = String(originalFileName || "image").replace(/\.[^.]+$/, "") || "image";
    var text = typeof readText === "function" ? readText() : "";
    var firstHeading = "";
    var imageNameKey = "";
    if (text) {
      var fmMatch = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text);
      if (fmMatch) {
        var keyMatch = /(?:^|\n)imageNameKey\s*:\s*([^\r\n]+)/i.exec(fmMatch[1]);
        if (keyMatch) imageNameKey = keyMatch[1].trim().replace(/^["']|["']$/g, "");
      }
      var lines = text.split(/\r?\n/);
      for (var i = 0; i < lines.length; i++) {
        var h = /^#{1,6}\s+(.+?)\s*#*\s*$/.exec(lines[i]);
        if (h) {
          firstHeading = h[1].trim();
          break;
        }
      }
    }
    var now = new Date();
    var tpl = String(pattern || DEFAULT_PASTE_CFG.namePattern);
    var out = tpl.replace(/\{\{\s*([^}]+?)\s*\}\}/g, function (_, expr) {
      if (expr === "fileName") return fileStem;
      if (expr === "dirName") return dirName || "notes";
      if (expr === "firstHeading") return firstHeading || fileStem;
      if (expr === "imageNameKey") return imageNameKey || fileStem;
      if (expr === "originalName") return origStem;
      if (expr === "date" || expr === "DATE") return formatPasteDate("YYYYMMDDHHmmss", now);
      var dm = /^DATE:(.+)$/i.exec(expr);
      if (dm) return formatPasteDate(dm[1].trim(), now);
      return "";
    });
    return out.replace(/[\\/:*?"<>|\x00-\x1f]/g, "-").replace(/^[.\s-]+|[.\s]+$/g, "") || (fileStem + "-" + formatPasteDate("YYYYMMDDHHmmss", now));
  }

  function openPasteImageModal(file, dataUrl, ext, defaultName) {
    var modalEl = document.getElementById("paste-img-modal");
    var previewEl = document.getElementById("paste-img-preview");
    var infoEl = document.getElementById("paste-img-info");
    var nameInput = document.getElementById("paste-img-name");
    var extEl = document.getElementById("paste-img-ext");
    var dirInput = document.getElementById("paste-img-dir");
    var dirPickBtn = document.getElementById("paste-img-dir-pick");
    var linkPrevEl = document.getElementById("paste-img-link-preview");
    var okBtn = document.getElementById("paste-img-ok");
    var cancelBtn = document.getElementById("paste-img-cancel");
    var closeBtn = document.getElementById("paste-img-close");
    if (!modalEl || !nameInput) {
      return Promise.resolve({ fileName: defaultName, saveMode: pasteCfg.saveMode, saveDir: pasteCfg.saveDir });
    }

    return new Promise(function (resolve) {
      var curMode = pasteCfg.saveMode;
      var curDirArg = pasteCfg.saveDir;
      var curRelDir = "";
      var resolved = false;
      var composing = false;
      var dirReqSeq = 0;

      if (previewEl) {
        previewEl.onload = function () {
          if (infoEl) {
            var sizeKb = file.size ? (" · " + Math.max(1, Math.round(file.size / 1024)) + " KB") : "";
            infoEl.textContent = previewEl.naturalWidth + " × " + previewEl.naturalHeight + " px" + sizeKb;
          }
        };
        previewEl.src = dataUrl;
      }
      if (infoEl) infoEl.textContent = file.name || ("image." + ext);
      if (extEl) extEl.textContent = "." + ext;
      nameInput.value = defaultName;
      if (dirInput) dirInput.value = "正在解析目录…";

      var refreshLinkPreview = function () {
        if (!linkPrevEl) return;
        var stem = nameInput.value.trim().replace(/[\\/:*?"<>|\x00-\x1f]/g, "-") || defaultName;
        var fname = /\.(png|jpe?g|gif|webp|svg|bmp|ico)$/i.test(stem) ? stem : (stem + "." + ext);
        if (pasteCfg.linkStyle === "wiki") {
          linkPrevEl.textContent = "![[" + fname + "]]";
        } else {
          var prefix = curRelDir ? (curRelDir.replace(/\/+$/, "") + "/") : "";
          var mdUrl = (prefix + fname).replace(/%/g, "%25").replace(/ /g, "%20").replace(/#/g, "%23").replace(/\?/g, "%3F").replace(/\(/g, "%28").replace(/\)/g, "%29");
          linkPrevEl.textContent = "![](" + mdUrl + ")";
        }
      };

      var resolveTargetDir = function (mode, dirArg) {
        var mySeq = ++dirReqSeq;
        return api("/api/image/save-dir", {
          saveMode: mode,
          saveDir: dirArg,
          workspaceRoot: state.folder || ""
        }).then(function (r) {
          if (mySeq !== dirReqSeq || resolved) return;
          if (r && !r.error) {
            if (dirInput) dirInput.value = r.dir || "";
            curRelDir = r.relDir || "";
          } else if (dirInput) {
            dirInput.value = dirArg || "assets";
            curRelDir = "";
          }
          refreshLinkPreview();
        }).catch(function () {
          if (mySeq !== dirReqSeq || resolved) return;
          refreshLinkPreview();
        });
      };

      var cleanup = function (result) {
        if (resolved) return;
        resolved = true;
        document.removeEventListener("keydown", onKey, true);
        modalEl.removeEventListener("click", onBackdrop);
        nameInput.removeEventListener("input", refreshLinkPreview);
        nameInput.removeEventListener("compositionstart", onCompStart);
        nameInput.removeEventListener("compositionend", onCompEnd);
        if (okBtn) okBtn.removeEventListener("click", onConfirm);
        if (cancelBtn) cancelBtn.removeEventListener("click", onCancel);
        if (closeBtn) closeBtn.removeEventListener("click", onCancel);
        if (dirPickBtn) dirPickBtn.removeEventListener("click", onPickDir);
        modalEl.className = "img-modal is-hidden";
        syncModalBodyLock();
        resolve(result);
      };

      var onConfirm = function () {
        var raw = nameInput.value.trim();
        cleanup({
          fileName: raw || defaultName,
          saveMode: curMode,
          saveDir: curDirArg
        });
      };
      var onCancel = function () { cleanup(null); };
      var onBackdrop = function (ev) {
        if (ev.target === modalEl) onCancel();
      };
      var onCompStart = function () { composing = true; };
      var onCompEnd = function () { composing = false; };
      var onKey = function (ev) {
        if (composing || ev.isComposing || ev.keyCode === 229) return;
        if (dialogEl && dialogEl.className.indexOf("is-hidden") < 0) return;
        if (ev.key === "Escape") {
          ev.preventDefault();
          ev.stopImmediatePropagation();
          onCancel();
        } else if (ev.key === "Enter" && document.activeElement === nameInput) {
          ev.preventDefault();
          ev.stopImmediatePropagation();
          onConfirm();
        }
      };
      var onPickDir = function () {
        var hint = (dirInput && dirInput.value && dirInput.value !== "正在解析目录…") ? dirInput.value : (state.folder || "");
        pickNativeDialog("/api/dialog/open-folder", { dir: hint }, {
          title: "选择本次图片保存目录",
          label: "目标文件夹路径",
          value: hint,
          confirmLabel: "确定"
        }).then(function (chosen) {
          if (!chosen) return;
          curMode = "custom";
          curDirArg = chosen;
          resolveTargetDir(curMode, curDirArg);
        });
      };

      document.addEventListener("keydown", onKey, true);
      modalEl.addEventListener("click", onBackdrop);
      nameInput.addEventListener("input", refreshLinkPreview);
      nameInput.addEventListener("compositionstart", onCompStart);
      nameInput.addEventListener("compositionend", onCompEnd);
      if (okBtn) okBtn.addEventListener("click", onConfirm);
      if (cancelBtn) cancelBtn.addEventListener("click", onCancel);
      if (closeBtn) closeBtn.addEventListener("click", onCancel);
      if (dirPickBtn) dirPickBtn.addEventListener("click", onPickDir);

      modalEl.className = "img-modal";
      syncModalBodyLock();
      refreshLinkPreview();
      resolveTargetDir(curMode, curDirArg);
      setTimeout(function () {
        nameInput.focus();
        nameInput.select();
      }, 20);
    });
  }

  function uploadAndInsertImage(file) {
    if (!file || state.readonly) return;
    var savedPos = caretPos();
    var reader = new FileReader();
    reader.onload = function () {
      var dataUrl = String(reader.result || "");
      var rawExt = (String(file.name || "").match(/\.([a-z0-9]+)$/i) || [])[1] || "png";
      var ext = /^(png|jpe?g|gif|webp|svg|bmp|ico)$/i.test(rawExt) ? rawExt.toLowerCase() : "png";
      var suggested = renderPasteImageName(pasteCfg.namePattern, file.name);
      var choosePromise = pasteCfg.showModal
        ? openPasteImageModal(file, dataUrl, ext, suggested)
        : Promise.resolve({ fileName: suggested, saveMode: pasteCfg.saveMode, saveDir: pasteCfg.saveDir });

      choosePromise.then(function (choice) {
        if (!choice) {
          setCaret(savedPos.line, savedPos.col, true);
          return;
        }
        setConnBusy("正在保存图片…");
        return api("/api/image/save", {
          name: file.name || ("clipboard." + ext),
          fileName: choice.fileName,
          data: dataUrl,
          saveMode: choice.saveMode,
          saveDir: choice.saveDir,
          workspaceRoot: state.folder || "",
          linkStyle: pasteCfg.linkStyle
        }).then(function (r) {
          setConn(true);
          if (!r || r.error) {
            if (typeof showToast === "function") showToast("图片粘贴失败：" + ((r && r.error) || "未知错误"));
            setCaret(savedPos.line, savedPos.col, true);
            return;
          }
          setCaret(savedPos.line, savedPos.col, true);
          insertMultiline(r.markdown || ("![](" + r.url + ")"));
          if (typeof showToast === "function") {
            var dirLeaf = r.dir ? baseName(r.dir) : "";
            showToast("已保存图片至 " + (dirLeaf ? (dirLeaf + "/") : "") + (r.fileName || ""));
          }
          if (state.folder && typeof refreshFolder === "function") {
            state.treeCache = {};
            refreshFolder((state.meta && state.meta.path && folderOf(state.meta.path)) || state.folder);
          }
        }).catch(function () {
          setConn(true);
          if (typeof showToast === "function") showToast("图片粘贴失败：请求异常");
          setCaret(savedPos.line, savedPos.col, true);
        });
      });
    };
    reader.readAsDataURL(file);
  }

  write.addEventListener("paste", function (ev) {
    if (state.readonly) { ev.preventDefault(); return; }
    var cd = ev.clipboardData || window.clipboardData;
    if (!cd) return;
    var items = cd.items;
    if (items) {
      for (var i = 0; i < items.length; i++) {
        if (items[i].type && items[i].type.indexOf("image/") === 0) {
          ev.preventDefault();
          var blob = items[i].getAsFile();
          if (blob) uploadAndInsertImage(blob);
          return;
        }
      }
    }
    ev.preventDefault();
    var data = cd.getData("text/plain");
    if (data) insertMultiline(data.replace(/\r\n/g, "\n"));
  });

  write.addEventListener("drop", function (ev) {
    ev.preventDefault();
    if (state.readonly) return;
    var files = ev.dataTransfer && ev.dataTransfer.files;
    if (!files || !files.length) return;
    var f = files[0];
    if (f.type && f.type.indexOf("image/") === 0 || /\.(png|jpe?g|gif|webp|svg|bmp)$/i.test(f.name || "")) {
      uploadAndInsertImage(f);
      return;
    }
    var reader = new FileReader();
    reader.onload = function () {
      insertMultiline(String(reader.result).replace(/\r\n/g, "\n"));
    };
    reader.readAsText(f);
  });

  // Marker reveal follows the caret. A stale refresh must never move the caret
  // back into text the user just typed, so it is skipped while an edit is in
  // flight and the position is recomputed inside the timer.
  /// Reveal the inline marker pair that the caret sits inside, hide the rest.
  function refreshInlineMarkers() {
    var row = lineRow(domIndexOf(state.active));
    if (!row) return;
    var items = [];
    var pos = 0;
    for (var i = 0; i < row.children.length; i++) {
      var ch = row.children[i];
      if (ch.getAttribute && ch.getAttribute("data-ui")) continue;
      var text = ch.textContent || "";
      items.push({
        el: ch,
        start: pos,
        end: pos + text.length,
        text: text,
        inlineMarker: ch.classList.contains("md-marker") && !ch.classList.contains("md-prefix")
      });
      pos += text.length;
    }
    for (var m = 0; m < items.length; m++) {
      if (items[m].inlineMarker) items[m].el.classList.remove("is-open");
    }
    if (!pos) return;
    var col = caretPos().col;
    var pairs = { "\u0060": "\u0060", "**": "**", "*": "*", "~~": "~~", "==": "==", "[": "]", "(": ")" };
    var stack = [];
    for (var k = 0; k < items.length; k++) {
      var it = items[k];
      if (!it.inlineMarker) continue;
      var top = stack[stack.length - 1];
      // Ticks and asterisks are symmetric: the same text opens and closes, so
      // try to close first and only then treat the run as an opener.
      if (top && top.close === it.text) {
        stack.pop();
        // half-open: a caret right after the closing marker is already outside
        if (col >= top.it.start && col < it.end) {
          top.it.el.classList.add("is-open");
          it.el.classList.add("is-open");
        }
      } else if (pairs[it.text]) {
        stack.push({ it: it, close: pairs[it.text] });
      }
    }
  }

  document.addEventListener("selectionchange", function () {
    // pure DOM work: it must not wait for the engine round-trip
    clearTimeout(selectionTimer);
    if (!composing && !state.table) refreshInlineMarkers();
    if (inFlight || composing || state.table) return;
    selectionTimer = setTimeout(function () {
      if (inFlight || composing) return;
      if (state.table) return;
      var anchor = window.getSelection().anchorNode;
      if (!anchor || !write.contains(anchor) || insideTable(anchor)) return;
      var row = rowOf(anchor);
      if (!row) return;
      var p = caretPos();
      if (srcLine(p.line) === lastActive) {
        refreshInlineMarkers();
        return;
      }
      var savedTop = scroller.scrollTop;
      var src = srcLine(p.line);
      var myEpoch = docEpoch;
      var mySeq = editSeq;
      api("/api/view", { active: src }).then(function (r) {
        if (myEpoch !== docEpoch || mySeq !== editSeq || !r || !r.view || inFlight || state.table || composing) return;
        lastActive = src;
        paint(r.view);
        // the repaint re-anchors the virtual window, so the ordinal we captured
        // before the request points at a different line now: go through the
        // source line (identity mapping for documents that are not windowed)
        setCaret(domIndexOf(src), p.col, true);
        scroller.scrollTop = savedTop;
      });
    }, 90);
  });

  // ----- commands -----

  function toggleSource() {
    // A pending table edit must land before the whole view is replaced.
    if (state.table) {
      commitTable({ then: toggleSource, keepCaret: true });
      return;
    }
    var pos = caretPos();
    var targetSrc = srcLine(pos.line);
    var my = ++editSeq;
    setConnBusy(state.source ? "回到编辑模式…" : "切换到源码模式…");
    // Toggle on the server: another tab may have changed the mode already, so a
    // locally computed target would silently become a no-op.
    api("/api/mode/toggle", { active: targetSrc }).then(function (r) {
      if (r.error) {
        console.warn("mode toggle failed:", r.error);
        return;
      }
      if (my !== editSeq) return;          // a newer edit won the race
      paint(r.view);
      paintMeta(r.view, r.state);
      setSourceUi(r.source);
      setCaret(domIndexOf(targetSrc), pos.col);
    });
  }

  /// prev.line is a *source* line: undo/redo repaints the whole document, and a
  /// windowed repaint moves every DOM ordinal under us.
  function restoreCaret(r, prev) {
    setCaret(Math.max(0, domIndexOf(prev.line)), prev.col || 0);
  }

  function undo() {
    if (state.readonly) { if (typeof showToast === "function") showToast("当前为只读模式"); return; }
    var tableHint = state.table ? { start: state.table.start, focus: state.table.focus } : null;
    var pos = caretPos();
    var prev = { line: srcLine(pos.line), col: pos.col };
    var savedTop = scroller.scrollTop;
    var my = ++editSeq;
    api("/api/undo", { active: tableHint ? tableHint.start : prev.line }).then(function (r) {
      if (my !== editSeq) return;
      if (!r || r.error || r.text === null || r.text === undefined) return;
      if (state.table) state.table = null;
      setDocLinesFromText(r.text);
      paint(r.view); paintMeta(r.view, r.state);
      scroller.scrollTop = savedTop;
      if (tableHint) {
        var tables = (r.view && r.view.tables) || [];
        for (var i = 0; i < tables.length; i++) {
          if (tables[i].start === tableHint.start || (tableHint.start >= tables[i].start && tableHint.start <= tables[i].end)) {
            enterTable(tables[i].start, tableHint.focus ? tableHint.focus.r : 0, tableHint.focus ? tableHint.focus.c : 0);
            scroller.scrollTop = savedTop;
            return;
          }
        }
      }
      restoreCaret(r, prev);
    });
  }

  function redo() {
    if (state.readonly) { if (typeof showToast === "function") showToast("当前为只读模式"); return; }
    var tableHint = state.table ? { start: state.table.start, focus: state.table.focus } : null;
    var pos = caretPos();
    var prev = { line: srcLine(pos.line), col: pos.col };
    var savedTop = scroller.scrollTop;
    var my = ++editSeq;
    api("/api/redo", { active: tableHint ? tableHint.start : prev.line }).then(function (r) {
      if (my !== editSeq) return;
      if (!r || r.error || r.text === null || r.text === undefined) return;
      if (state.table) state.table = null;
      setDocLinesFromText(r.text);
      paint(r.view); paintMeta(r.view, r.state);
      scroller.scrollTop = savedTop;
      if (tableHint) {
        var tables = (r.view && r.view.tables) || [];
        for (var i = 0; i < tables.length; i++) {
          if (tables[i].start === tableHint.start || (tableHint.start >= tables[i].start && tableHint.start <= tables[i].end)) {
            enterTable(tables[i].start, tableHint.focus ? tableHint.focus.r : 0, tableHint.focus ? tableHint.focus.c : 0);
            scroller.scrollTop = savedTop;
            return;
          }
        }
      }
      restoreCaret(r, prev);
    });
  }

  function save() {
    if (state.table) {
      commitTable({ then: save, keepCaret: true });
      return;
    }
    // Android shell: the file lives behind a SAF content URI, so the native
    // side decides whether to overwrite it or ask for a new location.
    if (nativeBridge) {
      api("/api/save", {}).then(function (r) {
        if (r && r.error) { alert("保存失败：" + r.error); return; }
        if (r && r.state) paintMeta(state.view, r.state);
      });
      return;
    }
    var known = state.meta && state.meta.path;
    if (known) {
      // Saving an already-named document used to fall through to the "save as"
      // prompt with a null target and return, so Ctrl+S did nothing whenever
      // autosave was off. Write it back to the path the engine already has.
      api("/api/save", { path: known }).then(function (r) {
        if (r && r.error) { alert("保存失败：" + r.error); return; }
        if (r && r.state) paintMeta(state.view, r.state);
      });
      return;
    }
    var fallbackName = defaultExportStem() + ".md";
    pickNativeDialog(
      "/api/dialog/save-file",
      { dir: state.folder || "", defaultName: fallbackName, kind: "md" },
      { title: "保存文件", label: "保存路径", value: "note.md", placeholder: "note.md", confirmLabel: "保存" }
    ).then(function (target) {
      if (!target) return;   // cancelled
      api("/api/save", { path: target }).then(function (r) {
        if (r && r.error) { alert("保存失败：" + r.error); return; }
        if (r && r.state) paintMeta(state.view, r.state);
      });
    });
  }

  function openFile() {
    if (nativeBridge && nativeBridge.pickFile) {
      nativeBridge.pickFile();
      return;
    }
    var curPath = state.meta && state.meta.path ? state.meta.path : "";
    var startDir = curPath ? folderOf(curPath) : (state.folder || "");
    pickNativeDialog(
      "/api/dialog/open-file",
      { dir: startDir },
      { title: "打开文件", label: "文件路径", value: curPath, placeholder: "完整文件路径", confirmLabel: "打开" }
    ).then(function (p) {
      if (!p) return;
      var myEpoch = ++docEpoch;
      editSeq += 1;
      api("/api/open", { path: p }).then(function (r) {
        if (myEpoch !== docEpoch) return;
        if (!r || r.error) { if (typeof showToast === "function") showToast("打开失败：" + ((r && r.error) || "未知错误")); return; }
        if (typeof r.text === "string") setDocLinesFromText(r.text);
        paint(r.view); paintMeta(r.view, r.state);
        setCaret(0, 0);
        revealCurrentFile();
      });
    });
  }

  function exportHtml() {
    var base = state.meta && state.meta.path ? state.meta.path.replace(/\.[^.\\/]+$/, "") : defaultExportStem();
    var startDir = (state.meta && state.meta.path ? folderOf(state.meta.path) : "") || state.folder || "";
    var defName = (baseName(base) || defaultExportStem()) + ".html";
    pickNativeDialog(
      "/api/dialog/save-file",
      { dir: startDir, defaultName: defName, kind: "html" },
      { title: "导出 HTML", label: "导出路径", value: base + ".html", placeholder: "export.html", confirmLabel: "导出" }
    ).then(function (p) {
      if (!p) return;
      api("/api/export", { path: p, allowRawHtml: false }, { timeout: 60000 }).then(function (r) {
        if (!r || r.error) { if (typeof showToast === "function") showToast("导出失败：" + ((r && r.error) || "未知错误")); return; }
        if (typeof showToast === "function") showToast("HTML 已导出：" + (r.exported || p));
      });
    });
  }

  var binaryExportBusy = false;

  window.__mdrsExportDone = function (ok, msg) {
    binaryExportBusy = false;
    if (msg && typeof showToast === "function") showToast(msg);
  };

  function exportPng() {
    if (binaryExportBusy) return;
    var isDark = document.body.getAttribute("data-theme") === "dark";
    var stem = defaultExportStem();
    if (embedMode && nativeBridge && nativeBridge.exportPng) {
      binaryExportBusy = true;
      closeSettings(true);
      if (typeof showToast === "function") showToast("正在渲染 PNG 长图…");
      nativeBridge.exportPng(JSON.stringify({
        widthPx: 540,
        dark: isDark,
        showTitle: true,
        fileName: stem + ".png"
      }));
      return;
    }
    var base = state.meta && state.meta.path ? state.meta.path.replace(/\.[^.\\/]+$/, "") : stem;
    var startDir = (state.meta && state.meta.path ? folderOf(state.meta.path) : "") || state.folder || "";
    var defName = (baseName(base) || stem) + ".png";
    pickNativeDialog(
      "/api/dialog/save-file",
      { dir: startDir, defaultName: defName, kind: "png" },
      { title: "导出 PNG 长图", label: "导出路径", value: base + ".png", placeholder: "export.png", confirmLabel: "导出" }
    ).then(function (p) {
      if (!p) return;
      binaryExportBusy = true;
      if (typeof showToast === "function") showToast("正在渲染高清 PNG 长图…");
      api("/api/export/png", { path: p, widthPx: 860, dark: isDark, showTitle: true }, { timeout: 60000 }).then(function (r) {
        binaryExportBusy = false;
        if (!r || r.error) { if (typeof showToast === "function") showToast("导出长图失败：" + ((r && r.error) || "未知错误")); return; }
        if (typeof showToast === "function") showToast("PNG 长图已导出：" + (r.exported || p));
      }).catch(function () {
        binaryExportBusy = false;
        if (typeof showToast === "function") showToast("导出长图超时或失败");
      });
    });
  }

  function exportDocx() {
    if (binaryExportBusy) return;
    var stem = defaultExportStem();
    if (embedMode && nativeBridge && nativeBridge.exportDocx) {
      binaryExportBusy = true;
      closeSettings(true);
      if (typeof showToast === "function") showToast("正在生成 Word 文档…");
      nativeBridge.exportDocx(JSON.stringify({
        showTitle: false,
        fileName: stem + ".docx"
      }));
      return;
    }
    var base = state.meta && state.meta.path ? state.meta.path.replace(/\.[^.\\/]+$/, "") : stem;
    var startDir = (state.meta && state.meta.path ? folderOf(state.meta.path) : "") || state.folder || "";
    var defName = (baseName(base) || stem) + ".docx";
    pickNativeDialog(
      "/api/dialog/save-file",
      { dir: startDir, defaultName: defName, kind: "docx" },
      { title: "导出 Word 文档", label: "导出路径", value: base + ".docx", placeholder: "export.docx", confirmLabel: "导出" }
    ).then(function (p) {
      if (!p) return;
      binaryExportBusy = true;
      api("/api/export/docx", { path: p, showTitle: false }, { timeout: 60000 }).then(function (r) {
        binaryExportBusy = false;
        if (!r || r.error) { if (typeof showToast === "function") showToast("导出 Word 失败：" + ((r && r.error) || "未知错误")); return; }
        if (typeof showToast === "function") showToast("Word 文档已导出：" + (r.exported || p));
      }).catch(function () {
        binaryExportBusy = false;
        if (typeof showToast === "function") showToast("导出 Word 失败");
      });
    });
  }

  // ----- search scope: the open document, or every note under the folder -----

  var searchScope = "doc";   // "doc" | "all"

  /// The folder a library search walks: the panel's folder, else the one the
  /// open note lives in (the server falls back to the same place).
  function searchScopeRoot() {
    if (state.folder) return state.folder;
    var p = state.meta && state.meta.path;
    return p ? folderOf(p) : "";
  }

  var searchSummaryEl = document.getElementById("search-summary");
  var searchClearBtn = document.getElementById("search-q-clear");
  var searchReplaceRowEl = document.getElementById("search-replace-row");

  function setSearchSummary(text) {
    if (!searchSummaryEl) return;
    searchSummaryEl.textContent = text || "";
    searchSummaryEl.classList.toggle("is-hidden", !text);
  }

  function syncSearchClearBtn() {
    if (searchClearBtn) searchClearBtn.classList.toggle("is-hidden", !(qInput && qInput.value.length > 0));
  }

  function syncSearchChips() {
    var ids = ["opt-case", "opt-word", "opt-regex"];
    for (var i = 0; i < ids.length; i++) {
      var cb = document.getElementById(ids[i]);
      if (cb && cb.parentElement) cb.parentElement.classList.toggle("is-on", !!cb.checked);
    }
  }

  function syncSearchScopeUi() {
    var box = document.getElementById("search-scope");
    if (box) {
      var kids = box.querySelectorAll("button[data-scope]");
      for (var i = 0; i < kids.length; i++) {
        kids[i].className = kids[i].getAttribute("data-scope") === searchScope ? "is-on" : "";
      }
    }
    if (qInput) {
      qInput.placeholder = searchScope === "all" ? "在整个文件夹中查找" : "在文档中查找";
    }
    if (searchReplaceRowEl) {
      searchReplaceRowEl.classList.toggle("is-hidden", searchScope === "all");
    }
  }

  /// Open a note and put the caret on the matching line/column.
  function openPathAt(path, line, col) {
    var cur = state.meta && state.meta.path;
    var same = !!cur && pinPathNorm(cur).toLowerCase() === pinPathNorm(path).toLowerCase();
    if (same) {
      jumpTo(line, col);
      return Promise.resolve();
    }
    return Promise.resolve(openPath(path)).then(function (ok) {
      if (ok) jumpTo(line, col);
    });
  }

  /// Keep the tail of a long context without starting mid-word.
  function tailContext(text, max) {
    var s = String(text || "");
    if (s.length <= max) return s;
    var tail = s.slice(-max);
    var cut = tail.search(/[\s，。、；：]/);
    if (cut >= 0 && cut < 8) tail = tail.slice(cut + 1);
    return "…" + tail;
  }

  var searchDebounceTimer = 0;
  var searchReqSeq = 0;
  var searchComposing = false;

  /// Results grouped by file: name, then its matching lines.
  function renderAllResults(r) {
    if (!r || r.cancelled) return;
    if (!r || r.error) {
      resultsEl.replaceChildren();
      setSearchSummary("");
      resultsEl.appendChild(el("div", "search-empty", (r && r.error) || "搜索失败"));
      return;
    }
    var files = r.files || [];
    if (!files.length) {
      resultsEl.replaceChildren();
      setSearchSummary("0 处匹配");
      resultsEl.appendChild(el("div", "search-empty", "没有找到匹配结果"));
      return;
    }
    var totalHits = 0;
    files.forEach(function (f) { totalHits += Number(f.total) || (f.hits ? f.hits.length : 0); });
    setSearchSummary(files.length + " 个文件 · 共 " + totalHits + " 处匹配");
    var frag = document.createDocumentFragment();
    var rootLabel = readablePath(r.root || "") || (r.root || "");
    if (rootLabel) {
      var where = el("div", "search-root", "搜索范围：" + rootLabel);
      where.title = r.root || "";
      frag.appendChild(where);
    }
    files.forEach(function (f) {
      var head = el("div", "result-file");
      head.title = f.path;
      head.appendChild(el("span", "result-file-name", f.name));
      head.appendChild(el("span", "result-file-count", f.truncated ? f.total + "+" : String(f.total)));
      frag.appendChild(head);
      f.hits.forEach(function (h) {
        var btn = el("button", "result result-in-file");
        btn.appendChild(el("span", "ln", String(h.line + 1)));
        var text = el("span");
        // The engine hands over 60 characters of context on each side, which is
        // right for the document panel but pushes the keyword out of a narrow
        // list; keep enough to place the hit, never enough to hide it.
        var before = tailContext(h.before, 14);
        var after = String(h.after || "");
        if (after.length > 30) after = after.slice(0, 30) + "…";
        text.appendChild(document.createTextNode(before));
        text.appendChild(el("b", null, h.matched));
        text.appendChild(document.createTextNode(after));
        btn.appendChild(text);
        btn.setAttribute("data-path", f.path);
        btn.setAttribute("data-line", String(h.line));
        btn.setAttribute("data-col", String(h.col));
        frag.appendChild(btn);
      });
    });
    resultsEl.replaceChildren(frag);
  }

  window.__mdrsSearchAllResult = function (reqId, jsonText) {
    if (reqId !== searchReqSeq) return;
    try {
      var parsed = typeof jsonText === "string" ? JSON.parse(jsonText) : jsonText;
      renderAllResults(parsed);
    } catch (e) {
      renderAllResults({ error: "搜索结果解析失败" });
    }
  };

  function scheduleSearchPanel() {
    if (searchDebounceTimer) {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = 0;
    }
    if (!qInput.value) {
      searchPanel();
      return;
    }
    var delay = searchScope === "all" ? 240 : 90;
    searchDebounceTimer = setTimeout(function () {
      searchDebounceTimer = 0;
      searchPanel();
    }, delay);
  }

  function searchPanel() {
    if (searchDebounceTimer) {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = 0;
    }
    syncSearchClearBtn();
    var seq = ++searchReqSeq;
    var q = qInput.value;
    if (!q) {
      setSearchSummary("");
      resultsEl.replaceChildren();
      return;
    }
    var body = {
      q: q,
      case: document.getElementById("opt-case").checked,
      word: document.getElementById("opt-word").checked,
      regex: document.getElementById("opt-regex").checked
    };
    if (searchScope === "all") {
      var root = searchScopeRoot();
      if (root) body.root = root;
      body.limit = 200;
      body.perFile = 5;
      setSearchSummary("正在全库搜索…");
      if (nativeBridge && typeof nativeBridge.searchAllAsync === "function") {
        nativeBridge.searchAllAsync(seq, JSON.stringify(body));
        return;
      }
      api("/api/search/all", body).then(function (r) {
        if (seq !== searchReqSeq) return;
        renderAllResults(r);
      });
      return;
    }
    api("/api/search", body).then(function (r) {
      if (seq !== searchReqSeq) return;
      if (!r || r.error) {
        resultsEl.replaceChildren();
        setSearchSummary("");
        resultsEl.appendChild(el("div", "search-empty", (r && r.error) || "搜索失败"));
        return;
      }
      var hits = r.hits || [];
      setSearchSummary(hits.length ? ("共 " + hits.length + " 处匹配") : "0 处匹配");
      var frag = document.createDocumentFragment();
      for (var i = 0; i < hits.length; i++) {
        var h = hits[i];
        var btn = el("button", "result");
        btn.appendChild(el("span", "ln", String(h.line + 1)));
        var text = el("span");
        text.appendChild(document.createTextNode(h.before));
        text.appendChild(el("b", null, h.matched));
        text.appendChild(document.createTextNode(h.after));
        btn.appendChild(text);
        btn.setAttribute("data-line", String(h.line));
        btn.setAttribute("data-col", String(h.col));
        frag.appendChild(btn);
      }
      if (!hits.length) frag.appendChild(el("div", "search-empty", "没有找到匹配结果"));
      resultsEl.replaceChildren(frag);
    });
  }

  function replaceAll() {
    if (state.readonly) { if (typeof showToast === "function") showToast("当前为只读模式"); return; }
    var q = qInput.value;
    if (!q) return;
    var body = {
      q: q,
      with: document.getElementById("replace-with").value,
      case: document.getElementById("opt-case").checked,
      word: document.getElementById("opt-word").checked,
      regex: document.getElementById("opt-regex").checked
    };
    editSeq += 1;
    api("/api/replace", body).then(function (r) {
      if (r.error) { alert(r.error); return; }
      if (typeof r.text === "string") setDocLinesFromText(r.text);
      paint(r.view); paintMeta(r.view, r.state);
      searchPanel();
      setCaret(0, 0);
    });
  }

  function openPanel(which) {
    stopTreeDrag();
    var tabs = document.querySelectorAll(".tab");
    for (var i = 0; i < tabs.length; i++) {
      var on = tabs[i].getAttribute("data-panel") === which;
      tabs[i].className = "tab" + (on ? " is-on" : "");
    }
    document.getElementById("panel-outline").className = "panel" + (which === "outline" ? " is-on" : "");
    document.getElementById("panel-search").className = "panel" + (which === "search" ? " is-on" : "");
    document.getElementById("panel-files").className = "panel" + (which === "files" ? " is-on" : "");
    var linksPanel = document.getElementById("panel-links");
    if (linksPanel) linksPanel.className = "panel" + (which === "links" ? " is-on" : "");
    if (which === "links") refreshBacklinks(true);
  }

  // ----- backlinks panel -----

  var backlinksHeadEl = document.getElementById("backlinks-head");
  var backlinksListEl = document.getElementById("backlinks-list");
  var backlinksBadgeEl = document.getElementById("backlinks-badge");
  var backlinksReqSeq = 0;
  var backlinksTimer = 0;

  function renderBacklinks(items, infoMsg) {
    var count = items ? items.length : 0;
    if (backlinksBadgeEl) {
      backlinksBadgeEl.textContent = count > 99 ? "99+" : String(count);
      backlinksBadgeEl.classList.toggle("is-hidden", count === 0);
    }
    if (!backlinksHeadEl || !backlinksListEl) return;
    backlinksHeadEl.replaceChildren();
    var titleSpan = el("span", "");
    titleSpan.innerHTML = "引用当前文档 <b>" + count + "</b> 处";
    var refBtn = el("button", "mini", "刷新");
    refBtn.type = "button";
    refBtn.onclick = function () { refreshBacklinks(true); };
    backlinksHeadEl.appendChild(titleSpan);
    backlinksHeadEl.appendChild(refBtn);

    backlinksListEl.replaceChildren();
    if (infoMsg) {
      backlinksListEl.appendChild(el("div", "files-empty", infoMsg));
      return;
    }
    if (!count) {
      backlinksListEl.appendChild(el("div", "files-empty", "当前文件夹内暂无指向本笔记的 [[双链]] 或 Markdown 链接"));
      return;
    }
    items.forEach(function (it) {
      var btn = el("button", "backlink-item");
      btn.type = "button";
      var top = el("div", "backlink-top");
      top.appendChild(el("span", "backlink-name", it.name || baseName(it.path)));
      top.appendChild(el("span", "backlink-tag", (it.kind === "wikilink" ? "双链" : "链接") + " L" + ((it.line || 0) + 1)));
      btn.appendChild(top);
      if (it.preview) btn.appendChild(el("div", "backlink-preview", it.preview));
      btn.title = readablePath(it.path) + " (第 " + ((it.line || 0) + 1) + " 行)";
      btn.onclick = function () {
        closeSidebarOnMobile();
        openPathAt(it.path, it.line || 0, 0);
      };
      backlinksListEl.appendChild(btn);
    });
  }

  function refreshBacklinks(immediate) {
    clearTimeout(backlinksTimer);
    var run = function () {
      var docPath = state.meta && state.meta.path ? state.meta.path : "";
      if (!docPath) {
        renderBacklinks([], "保存笔记后即可扫描全库反向链接");
        return;
      }
      if (docPath.indexOf("://") >= 0) {
        renderBacklinks([], "移动端 SAF 虚拟文档暂不支持自动扫描反链，可使用「全库搜索」查找文档名");
        return;
      }
      var reqId = ++backlinksReqSeq;
      api("/api/fs/backlinks", { root: searchScopeRoot() }).then(function (r) {
        if (reqId !== backlinksReqSeq) return;
        if (!r || r.error) {
          renderBacklinks([], (r && r.error) || "反链扫描失败");
          return;
        }
        renderBacklinks(r.backlinks || [], "");
      }).catch(function () {});
    };
    if (immediate) run();
    else backlinksTimer = setTimeout(run, 350);
  }

  // ----- table editing -----
  //
  // Tables render as a real grid at all times; clicking swaps in the editable one.
  // Two extensions beyond plain GFM:
  //   * inline markup inside cells is rendered (spans keep textContent == source),
  //   * a cell whose whole text is "^" merges up, "<" merges left (row/colspan).
  // Navigation commits the whole table through Rust, which re-serialises the pipes.

  function cloneModel(m) {
    return {
      align: (m.align || []).slice(),
      header: (m.header || []).slice(),
      rows: (m.rows || []).map(function (r) { return r.slice(); })
    };
  }

  /// Expand merge markers into anchors with spans.
  ///
  /// Only direct neighbourhood merges are honoured: "^" merges into the cell
  /// above and "<" into the cell to the left, and only when that neighbour is
  /// itself an anchor. Anything else keeps the marker literal, which keeps the
  /// geometry consistent (a cell cannot be swallowed twice).
  function buildGrid(model) {
    var allRows = [model.header].concat(model.rows);
    var rows = allRows.length;
    var cols = model.header.length;
    var spans = {};      // "r,c" -> {rs, cs} for anchors only
    var anchorAt = {};   // "r,c" -> "ar,ac"

    for (var r = 0; r < rows; r++) {
      for (var c = 0; c < cols; c++) {
        var text = (allRows[r] && allRows[r][c]) || "";
        var key = r + "," + c;
        if (text === "^" && r > 0 && spans[(r - 1) + "," + c]) {
          spans[(r - 1) + "," + c].rs += 1;
          anchorAt[key] = (r - 1) + "," + c;
          continue;
        }
        if (text === "<" && c > 0 && spans[r + "," + (c - 1)]) {
          spans[r + "," + (c - 1)].cs += 1;
          anchorAt[key] = r + "," + (c - 1);
          continue;
        }
        spans[key] = { rs: 1, cs: 1 };
        anchorAt[key] = key;
      }
    }

    return {
      allRows: allRows,
      rows: rows,
      cols: cols,
      spans: spans,
      owner: anchorAt,
      isAnchor: function (r, c) { return !!spans[r + "," + c]; },
      anchorOf: function (r, c) {
        var k = anchorAt[r + "," + c];
        if (!k) return { r: r, c: c };
        var parts = k.split(",");
        return { r: parseInt(parts[0], 10), c: parseInt(parts[1], 10) };
      }
    };
  }

  function cellRuns(model, r, c) {
    var runs = r === 0 ? (model.headerRuns || [])[c] : ((model.rowRuns || [])[r - 1] || [])[c];
    return runs && runs.length ? runs : [{ t: (r === 0 ? model.header[c] : model.rows[r - 1][c]) || "", c: "md-text" }];
  }

  function cellNode(tag, r, c, runs, editable, rs, cs) {
    var n = document.createElement(tag);
    n.setAttribute("contenteditable", editable ? "true" : "false");
    n.setAttribute("spellcheck", "false");
    n.setAttribute("data-r", String(r));
    n.setAttribute("data-c", String(c));
    if (rs && rs > 1) n.setAttribute("rowspan", String(rs));
    if (cs && cs > 1) n.setAttribute("colspan", String(cs));
    for (var i = 0; i < runs.length; i++) {
      var span = document.createElement("span");
      span.className = runs[i].c;
      span.textContent = runs[i].t;
      n.appendChild(span);
    }
    return n;
  }

  function buildTableShell(model, start, end, editable) {
    var shell = el("div", "md-table-shell " + (editable ? "editing" : "view"));
    shell.setAttribute("contenteditable", "false");
    shell.setAttribute("data-start", String(start));
    shell.setAttribute("data-end", String(end));

    if (editable) {
      var TABLE_SVGS = {
        "row-add": '<svg viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="4" rx="1"/><path d="M8 9.5v5M5.5 12h5"/></svg>',
        "row-del": '<svg viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="4" rx="1"/><path d="M5.5 12h5"/></svg>',
        "col-add": '<svg viewBox="0 0 16 16"><rect x="2.5" y="2" width="4" height="12" rx="1"/><path d="M12 5.5v5M9.5 8h5"/></svg>',
        "col-del": '<svg viewBox="0 0 16 16"><rect x="2.5" y="2" width="4" height="12" rx="1"/><path d="M9.5 8h5"/></svg>',
        "merge-up": '<svg viewBox="0 0 16 16"><rect x="2.5" y="2" width="11" height="12" rx="1.2" stroke-dasharray="2 1.5"/><path d="M8 11.5V4.5M5.5 7L8 4.5 10.5 7"/></svg>',
        "merge-left": '<svg viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="11" rx="1.2" stroke-dasharray="2 1.5"/><path d="M11.5 8H4.5M7 5.5L4.5 8 7 10.5"/></svg>',
        "split": '<svg viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="11" rx="1.2"/><path d="M8 2.5v11M5.5 8H3.5M12.5 8h-2"/></svg>',
        "align-left": '<svg viewBox="0 0 16 16"><path d="M2.5 4h11M2.5 8h7M2.5 12h9"/></svg>',
        "align-center": '<svg viewBox="0 0 16 16"><path d="M2.5 4h11M4.5 8h7M3.5 12h9"/></svg>',
        "align-right": '<svg viewBox="0 0 16 16"><path d="M2.5 4h11M6.5 8h7M4.5 12h9"/></svg>'
      };
      var makeBtn = function (it) {
        var btn = el("button", "tbtn" + (it.text ? " has-label" : " icon-only"));
        btn.setAttribute("data-act", it.act);
        btn.setAttribute("type", "button");
        btn.title = it.title;
        btn.innerHTML = TABLE_SVGS[it.act] + (it.text ? "<span>" + it.text + "</span>" : "");
        btn.addEventListener("mousedown", function (e) {
          e.preventDefault();
          e.stopPropagation();
          applyTableOp(it.act);
        });
        return btn;
      };

      // Top bar: Column tools + Merge/Split + Alignment (left-to-right)
      var topTools = el("div", "md-table-tools md-table-tools-top");
      var topGroups = [
        [
          { act: "col-add", title: "在右侧插入一列" },
          { act: "col-del", title: "删除当前列" }
        ],
        [
          { act: "row-add", title: "在下方插入一行" },
          { act: "row-del", title: "删除当前行" }
        ],
        [
          { act: "merge-up", title: "向上合并单元格 (^)" },
          { act: "merge-left", title: "向左合并单元格 (<)" },
          { act: "split", title: "拆分单元格" }
        ],
        [
          { act: "align-left", title: "当前列左对齐" },
          { act: "align-center", title: "当前列居中对齐" },
          { act: "align-right", title: "当前列右对齐" }
        ]
      ];
      for (var gi = 0; gi < topGroups.length; gi++) {
        var gEl = el("div", "tgroup");
        for (var ai = 0; ai < topGroups[gi].length; ai++) {
          gEl.appendChild(makeBtn(topGroups[gi][ai]));
        }
        topTools.appendChild(gEl);
      }
      shell.appendChild(topTools);


    }

    var grid = buildGrid(model);
    var table = document.createElement("table");
    table.className = "md-table-grid";
    var thead = document.createElement("thead");
    var tbody = document.createElement("tbody");

    for (var r = 0; r < grid.rows; r++) {
      var tr = document.createElement("tr");
      for (var c = 0; c < grid.cols; c++) {
        var key = r + "," + c;
        var own = grid.owner[key];
        if (own !== key) continue;                    // covered by a merged cell
        var sp = grid.spans[key] || { rs: 1, cs: 1 };
        var tag = r === 0 ? "th" : "td";
        var cell = cellNode(tag, r, c, cellRuns(model, r, c), editable, sp.rs, sp.cs);
        cell.style.textAlign = model.align[c] || "";
        tr.appendChild(cell);
      }
      if (r === 0) thead.appendChild(tr); else tbody.appendChild(tr);
    }
    table.appendChild(thead);
    table.appendChild(tbody);
    var tableWrap = document.createElement("div");
    tableWrap.className = "md-table-scroll";
    tableWrap.appendChild(table);
    shell.appendChild(tableWrap);
    return shell;
  }

  function replaceBlockDom(start, end, node) {
    var victims = [];
    for (var i = 0; i < write.children.length; i++) {
      var ch = write.children[i];
      var nAttr = ch.getAttribute && ch.getAttribute("data-n");
      if (nAttr !== null && nAttr !== "") {
        var n = parseInt(nAttr, 10);
        if (n >= start && n <= end) victims.push(ch);
      }
    }
    if (!victims.length) return;
    var anchor = victims[victims.length - 1].nextSibling;
    for (var k = 0; k < victims.length; k++) write.removeChild(victims[k]);
    write.insertBefore(node, anchor);
  }

  function viewModelFromTable(t) {
    return {
      align: (t.align || []).slice(),
      header: t.header.map(function (c) { return c.text; }),
      headerRuns: t.header.map(function (c) { return c.runs; }),
      rows: t.rows.map(function (r) { return r.map(function (c) { return c.text; }); }),
      rowRuns: t.rows.map(function (r) { return r.map(function (c) { return c.runs; }); })
    };
  }

  /// Render every table block as a read-only grid and cache its source lines.
  function decorateTables(view) {
    state.tableLines = {};
    var tables = view.tables || [];
    for (var i = tables.length - 1; i >= 0; i--) {
      var t = tables[i];
      var lines = [];
      for (var n = t.start; n <= t.end; n++) {
        var lv = view.lines[n];
        lines.push(lv ? lv.runs.map(function (x) { return x.t; }).join("") : "");
      }
      state.tableLines[t.start] = lines;
      replaceBlockDom(t.start, t.end, buildTableShell(viewModelFromTable(t), t.start, t.end, false));
    }
  }

  function readShellModel() {
    var shell = write.querySelector(".md-table-shell.editing");
    if (!shell || !state.table) return null;
    var model = cloneModel(state.table.model);
    var nodes = shell.querySelectorAll("[data-r][data-c]");
    for (var i = 0; i < nodes.length; i++) {
      var r = parseInt(nodes[i].getAttribute("data-r"), 10);
      var c = parseInt(nodes[i].getAttribute("data-c"), 10);
      var v = nodes[i].textContent || "";
      if (r === 0) model.header[c] = v;
      else if (model.rows[r - 1]) model.rows[r - 1][c] = v;
    }
    // Runs are recomputed by the server after the commit.
    model.headerRuns = null;
    model.rowRuns = null;
    return model;
  }

  function findTable(start) {
    var tables = (state.view && state.view.tables) || [];
    for (var i = 0; i < tables.length; i++) {
      if (tables[i].start === start) return tables[i];
    }
    return null;
  }

  function enterTable(start, hintRow, hintCol) {
    if (state.table) return;
    var t = findTable(start);
    if (!t) return;
    state.table = { start: t.start, end: t.end, model: viewModelFromTable(t), focus: { r: 0, c: 0 } };
    var shell = buildTableShell(state.table.model, t.start, t.end, true);
    var old = write.querySelector('.md-table-shell[data-start="' + t.start + '"]');
    if (old) old.replaceWith(shell);
    else replaceBlockDom(t.start, t.end, shell);
    rebuildLineMap();
    var row = typeof hintRow === "number" && hintRow >= 0 ? hintRow : 0;
    focusCell(row, typeof hintCol === "number" ? hintCol : 0);
  }

  function focusCell(r, c) {
    var shell = write.querySelector(".md-table-shell.editing");
    if (!shell || !state.table) return;
    var grid = buildGrid(state.table.model);
    var target = grid.anchorOf(Math.min(r, grid.rows - 1), Math.min(c, grid.cols - 1));
    var node = shell.querySelector('[data-r="' + target.r + '"][data-c="' + target.c + '"]');
    if (!node) return;
    var savedTop = scroller.scrollTop;
    node.focus({ preventScroll: true });
    var rng = document.createRange();
    rng.selectNodeContents(node);
    rng.collapse(false);
    var s = window.getSelection();
    s.removeAllRanges();
    s.addRange(rng);
    scroller.scrollTop = savedTop;
    state.table.focus = { r: target.r, c: target.c };
  }

  function commitTable(opts) {
    opts = opts || {};
    var model = opts.model || readShellModel();
    if (!model || !state.table) {
      if (opts.then) opts.then();
      return;
    }
    var start = state.table.start;
    var end = state.table.end;
    var savedTop = scroller.scrollTop;
    // Null out state.table BEFORE the async request so focusout from DOM removal
    // never fires a second concurrent /api/table/set with stale start..end bounds!
    state.table = null;
    inFlight = true;
    clearTimeout(selectionTimer);
    editSeq += 1;
    api("/api/table/set", { start: start, end: end, table: model }).then(function (r) {
      inFlight = false;
      if (r.error) {
        // The shell is still in the DOM with the user's cells, so hand the
        // editing state back instead of dropping the edit on the floor.
        alert("表格保存失败：" + r.error);
        state.table = { start: start, end: end, model: model, focus: { r: 0, c: 0 } };
        rebuildLineMap();
        return;
      }
      if (typeof r.text === "string") setDocLinesFromText(r.text);
      paint(r.view);
      paintMeta(r.view, r.state);
      scroller.scrollTop = savedTop;
      if (!opts.keepCaret) {
        // The table renders as one non-editable child; putting the caret inside it
        // collapses the selection to the document start. Land just after it.
        var t2 = null;
        var tables = r.view.tables || [];
        for (var ti = 0; ti < tables.length; ti++) {
          if (tables[ti].start === start) { t2 = tables[ti]; break; }
        }
        var afterSrc = t2 ? t2.end + 1 : end + 1;
        if (afterSrc < r.view.lines.length) {
          setCaret(domIndexOf(afterSrc), 0, true);
        } else {
          setCaret(Math.max(0, domIndexOf(start) - 1), 0, true);
        }
        scroller.scrollTop = savedTop;
      }
      if (opts.reenter) {
        var nt = null;
        var tables = r.view.tables || [];
        for (var i = 0; i < tables.length; i++) {
          if (tables[i].start === start || (start >= tables[i].start && start <= tables[i].end)) { nt = tables[i]; break; }
        }
        if (nt) enterTable(nt.start, opts.reenter.r, opts.reenter.c);
        scroller.scrollTop = savedTop;
      }
      if (opts.then) opts.then(r);
    });
  }

  function currentCell() {
    var node = document.activeElement;
    if (!node || !node.getAttribute) return null;
    var r = node.getAttribute("data-r");
    var c = node.getAttribute("data-c");
    if (r === null || c === null) return null;
    return { r: parseInt(r, 10), c: parseInt(c, 10), node: node };
  }

  function applyTableOp(act) {
    var model = readShellModel();
    if (!model) return;
    var cur = currentCell() || state.table.focus || { r: 0, c: 0 };
    var cols = model.header.length;
    var bodyRows = model.rows.length;
    var targetR = cur.r;
    var targetC = cur.c;
    var cellRef = function (r, c) {
      if (r === 0) return model.header;
      var row = model.rows[r - 1];
      return row || null;
    };

    if (act === "row-add") {
      // cur.r == 0 is header -> insert at body index 0 (right below header)
      // cur.r >= 1 is body row (cur.r - 1) -> insert at body index cur.r (right below current row)
      var at = Math.min(Math.max(cur.r, 0), bodyRows);
      model.rows.splice(at, 0, new Array(cols).fill(""));
      targetR = at + 1;
    } else if (act === "row-del") {
      if (bodyRows <= 1) return;
      var del = cur.r === 0 ? 0 : Math.min(cur.r - 1, bodyRows - 1);
      model.rows.splice(del, 1);
      targetR = Math.min(del + 1, model.rows.length);
    } else if (act === "col-add") {
      var atc = Math.min(cur.c + 1, cols);
      model.header.splice(atc, 0, "");
      model.align.splice(atc, 0, "none");
      for (var i = 0; i < model.rows.length; i++) model.rows[i].splice(atc, 0, "");
      targetC = atc;
    } else if (act === "col-del") {
      if (cols <= 1) return;
      model.header.splice(cur.c, 1);
      model.align.splice(cur.c, 1);
      for (var j = 0; j < model.rows.length; j++) model.rows[j].splice(cur.c, 1);
      targetC = Math.max(0, cur.c - 1);
    } else if (act === "merge-up") {
      if (cur.r === 0) return;
      var g1 = buildGrid(model);
      if (!g1.isAnchor(cur.r - 1, cur.c)) return;   // already swallowed by a merge
      var up = cellRef(cur.r, cur.c);
      if (!up) return;
      up[cur.c] = "^";
      targetR = cur.r - 1;
    } else if (act === "merge-left") {
      if (cur.c === 0) return;
      var g2 = buildGrid(model);
      if (!g2.isAnchor(cur.r, cur.c - 1)) return;
      var lf = cellRef(cur.r, cur.c);
      if (!lf) return;
      lf[cur.c] = "<";
      targetC = cur.c - 1;
    } else if (act === "split") {
      var sf = cellRef(cur.r, cur.c);
      if (!sf) return;
      var text = sf[cur.c];
      if (text === "^" || text === "<") {
        sf[cur.c] = "";
      } else {
        // Current cell is the anchor of a merged block: clear all cells merged into it!
        var gs = buildGrid(model);
        var key = cur.r + "," + cur.c;
        var cleared = false;
        for (var sr = 0; sr < gs.rows; sr++) {
          for (var sc = 0; sc < gs.cols; sc++) {
            var sk = sr + "," + sc;
            if (sk !== key && gs.owner[sk] === key) {
              var srow = cellRef(sr, sc);
              if (srow) { srow[sc] = ""; cleared = true; }
            }
          }
        }
        if (!cleared) return;
      }
    } else if (act === "align-left" || act === "align-center" || act === "align-right") {
      model.align[cur.c] = act === "align-left" ? "left" : act === "align-center" ? "center" : "right";
    } else {
      return;
    }

    state.table.model = model;
    commitTable({ model: model, reenter: { r: targetR, c: targetC }, keepCaret: true });
  }

  function onShellKeyDown(ev) {
    var cur = currentCell();
    if (!cur) return;
    var shell = write.querySelector(".md-table-shell.editing");
    if (!shell || !state.table) return;
    var grid = buildGrid(state.table.model);

    // Ctrl+A must stay inside the cell; otherwise it selects the whole document.
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "a") {
      ev.preventDefault();
      var rng = document.createRange();
      rng.selectNodeContents(cur.node);
      var sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(rng);
      return;
    }

    var step = function (dir) {
      var r = cur.r;
      var c = cur.c;
      var guard = 0;
      while (guard++ < grid.rows * grid.cols + 8) {
        c += dir;
        if (c >= grid.cols) { c = 0; r += 1; }
        if (c < 0) { c = grid.cols - 1; r -= 1; }
        if (r < 0) return { r: 0, c: 0 };
        if (r >= grid.rows) return { r: r, c: c, addRow: true };
        var key = r + "," + c;
        if (grid.owner[key] === key) return { r: r, c: c };
      }
      return { r: r, c: c };
    };

    if (ev.key === "Tab") {
      ev.preventDefault();
      var nx = step(ev.shiftKey ? -1 : 1);
      if (nx.addRow) {
        var m = readShellModel();
        m.rows.push(new Array(m.header.length).fill(""));
        state.table.model = m;
        var sh = buildTableShell(m, state.table.start, state.table.end, true);
        shell.replaceWith(sh);
        focusCell(grid.rows, 0);
        return;
      }
      focusCell(nx.r, nx.c);
      return;
    }

    if (ev.key === "Enter") {
      ev.preventDefault();
      var nextRow = cur.r + 1;
      if (nextRow >= grid.rows) {
        var mm = readShellModel();
        mm.rows.push(new Array(mm.header.length).fill(""));
        state.table.model = mm;
        var sh2 = buildTableShell(mm, state.table.start, state.table.end, true);
        shell.replaceWith(sh2);
        focusCell(grid.rows, cur.c);
        return;
      }
      focusCell(nextRow, cur.c);
      return;
    }

    if (ev.key === "Escape") {
      ev.preventDefault();
      commitTable();
      return;
    }
  }

  // ----- shortcut settings panel -----

  var settingsEl = document.getElementById("settings");
  var settingsOpen = false;

  // Settings is a multi-level sheet: the root page lists grouped rows, and rows
  // that carry "›" push onto a navigation stack inside the same dialog.
  var SET_PAGES = [
    "appearance", "font-picker", "history", "trash", "clean", "keymap",
    "about", "changelog", "docs", "privacy", "license"
  ];
  var DESKTOP_TOP_PAGES = {
    appearance: 1, history: 1, trash: 1, clean: 1, keymap: 1, about: 1
  };
  var DESKTOP_NAV_MAP = {
    "": "general",
    appearance: "appearance",
    "font-picker": "appearance",
    history: "history",
    trash: "trash",
    clean: "clean",
    keymap: "keymap",
    about: "about",
    changelog: "about",
    docs: "about",
    privacy: "about",
    license: "about"
  };
  var DESKTOP_TITLES = {
    general: "常规与导出",
    appearance: "外观与字体",
    history: "版本历史",
    trash: "回收站",
    clean: "附件清理",
    keymap: "快捷键",
    about: "关于点墨"
  };
  var setPageStack = [];
  var setPageNow = "";
  var setNavDir = "none";

  function isDesktopSettings() {
    return !embedMode && window.innerWidth >= 820;
  }

  function syncDesktopSetNav(activePage) {
    var nav = document.getElementById("desktop-set-nav");
    if (!nav) return;
    var activeTab = DESKTOP_NAV_MAP[activePage || ""] || "general";
    var btns = nav.querySelectorAll("button[data-dset]");
    for (var i = 0; i < btns.length; i++) {
      btns[i].classList.toggle("is-on", btns[i].getAttribute("data-dset") === activeTab);
    }
  }

  function resetSetScroll(id) {
    var node = document.getElementById(id);
    if (node) node.scrollTop = 0;
  }

  function renderSetView(keepScroll) {
    var top = setPageStack.length ? setPageStack[setPageStack.length - 1] : null;
    var activePage = top ? top.name : "";
    var desktop = isDesktopSettings();
    setPageNow = activePage;
    var pagesEl = settingsEl && settingsEl.querySelector(".settings-pages");
    if (pagesEl) pagesEl.setAttribute("data-nav-dir", setNavDir);
    var rootEl = document.getElementById("set-root");
    if (rootEl) rootEl.classList.toggle("is-hidden", !!activePage);
    SET_PAGES.forEach(function (p) {
      var node = document.getElementById("set-page-" + p);
      if (node) node.classList.toggle("is-hidden", p !== activePage);
    });
    var titleEl = document.getElementById("settings-title");
    if (titleEl) {
      titleEl.textContent = desktop
        ? ((top && top.title) || DESKTOP_TITLES.general)
        : (top ? top.title : "设置");
    }
    var showBack = desktop
      ? (setPageStack.length > 1 || (!!activePage && !DESKTOP_TOP_PAGES[activePage]))
      : !!top;
    var back = document.getElementById("set-back");
    if (back) back.classList.toggle("is-hidden", !showBack);
    syncDesktopSetNav(activePage);
    if (!keepScroll) resetSetScroll(activePage ? ("set-page-" + activePage) : "set-root");
    if (!keepScroll) {
      if (activePage === "history") loadSnapshots();
      if (activePage === "trash") loadTrash();
      if (activePage === "about") showVersion();
      if (!activePage) refreshSetCounts();
    }
  }

  function openSetPage(name, title) {
    if (!name) return;
    setNavDir = "forward";
    if (isDesktopSettings() && DESKTOP_TOP_PAGES[name]) {
      setPageStack = [{ name: name, title: title || DESKTOP_TITLES[name] || "设置" }];
    } else {
      setPageStack.push({ name: name, title: title || "设置" });
    }
    renderSetView();
  }

  function popSetPage() {
    if (!setPageStack.length) return false;
    setNavDir = "back";
    setPageStack.pop();
    renderSetView();
    return true;
  }

  function resetSetPages() {
    setNavDir = "none";
    setPageStack = [];
    renderSetView();
  }

  function settingsSection() {
    resetSetPages();
  }

  /// The root page shows a one-line summary next to each row.
  function refreshSetCounts() {
    if (typeof syncAppearanceSummary === "function") syncAppearanceSummary();
    api("/api/snapshots", {}).then(function (r) {
      var el = document.getElementById("val-history");
      if (!el) return;
      var n = (r && r.snapshots ? r.snapshots.length : 0);
      el.textContent = n ? n + " 个快照" : "还没有快照";
    }).catch(function () {});
    api("/api/trash", {}).then(function (r) {
      var el = document.getElementById("val-trash");
      if (!el) return;
      var n = (r && r.items ? r.items.length : 0);
      el.textContent = n ? n + " 项" : "空";
    }).catch(function () {});
  }


  function formatSnapTime(sec) {
    if (!sec) return "";
    var d = new Date(sec * 1000);
    var now = new Date();
    var pad = function (n) { return (n < 10 ? "0" : "") + n; };
    var hm = pad(d.getHours()) + ":" + pad(d.getMinutes());
    if (d.getFullYear() === now.getFullYear()
      && d.getMonth() === now.getMonth()
      && d.getDate() === now.getDate()) {
      return "今天 " + hm + ":" + pad(d.getSeconds());
    }
    if (d.getFullYear() === now.getFullYear()) {
      return pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + " " + hm;
    }
    return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + " " + hm;
  }

  function renderDataEmpty(iconPath, title, sub) {
    var wrap = el("div", "data-empty");
    wrap.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true">' + iconPath + '</svg>';
    wrap.appendChild(el("div", "data-empty-title", title));
    if (sub) wrap.appendChild(el("div", "data-empty-sub", sub));
    return wrap;
  }

  function loadSnapshots() {
    var box = document.getElementById("history-list");
    var docEl = document.getElementById("history-doc-name");
    var badgeEl = document.getElementById("history-count-badge");
    if (!box) return;
    box.replaceChildren(el("div", "kmap-hint", "加载中…"));
    api("/api/snapshots", {}).then(function (r) {
      box.replaceChildren();
      var docPath = (r && typeof r.docPath === "string") ? r.docPath : "";
      var docTitle = (r && r.docTitle) || "";
      if (docEl) docEl.textContent = docTitle || defaultExportStem();
      var list = (r && r.snapshots) || [];
      if (badgeEl) badgeEl.textContent = list.length ? (list.length + " 个版本") : "暂无";
      if (!list.length) {
        box.appendChild(renderDataEmpty(
          '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
          "暂无历史版本",
          "保存当前文档后将自动生成快照"
        ));
        return;
      }
      var card = el("div", "set-card");
      list.forEach(function (s) {
        var row = el("div", "history-row");
        var info = el("div", "history-info");
        var top = el("div", "history-top");
        var dt = formatSnapTime(s.time);
        top.appendChild(el("span", "history-meta", dt || ("版本 #" + s.id)));
        top.appendChild(el("span", "history-stat", s.lines + " 行 · " + s.chars + " 字"));
        info.appendChild(top);
        if (s.preview) info.appendChild(el("div", "history-preview", s.preview));
        row.appendChild(info);
        var btn = el("button", "data-action-btn", "恢复");
        btn.setAttribute("type", "button");
        var doRestore = function () {
          var restoreEpoch = docEpoch;
          editSeq += 1;
          api("/api/snapshots/restore", { id: s.id, docPath: docPath }).then(function (res) {
            if (restoreEpoch !== docEpoch) return;
            if (!res || res.error) {
              if (typeof showToast === "function") showToast((res && res.error) || "恢复失败");
              loadSnapshots();
              return;
            }
            if (res.view) {
              docEpoch += 1;
              if (typeof res.text === "string") setDocLinesFromText(res.text);
              paint(res.view);
              paintMeta(res.view, res.state);
              setCaret(0, 0);
              scheduleAutoSave();
              closeSettings(true);
              if (typeof showToast === "function") showToast("已恢复到所选版本（恢复前内容已自动备份）");
            }
          });
        };
        btn.addEventListener("click", function () {
          if (state.readonly) {
            showDialog({
              title: "当前处于只读模式",
              body: "恢复历史版本会修改当前文档内容，是否退出只读模式并继续恢复？",
              actions: [
                { label: "取消" },
                {
                  label: "退出只读并恢复",
                  primary: true,
                  onClick: function () {
                    setReadonly(false, true);
                    doRestore();
                  }
                }
              ]
            });
            return;
          }
          doRestore();
        });
        row.appendChild(btn);
        card.appendChild(row);
      });
      box.appendChild(card);
    });
  }

  function openSettings() {
    settingsOpen = true;
    settingsEl.className = "settings";
    settingsEl.setAttribute("aria-hidden", "false");
    syncModalBodyLock();
    resetSetPages();
    var optAuto = document.getElementById("opt-autosave");
    if (optAuto) optAuto.checked = !!state.autosave;
    var optRo = document.getElementById("opt-readonly");
    if (optRo) optRo.checked = !!state.readonly;
    var filterEl = document.getElementById("kmap-filter");
    if (filterEl) filterEl.value = "";
    showVersion();
    applyReadScale(readScale);
    if (!state.keymapDefaults) loadKeymapDefaults();
    else renderKeymap();
    var closeBtn = document.getElementById("settings-close");
    if (closeBtn) closeBtn.focus({ preventScroll: true });
  }

  function closeSettings(force) {
    if (!settingsOpen) return;
    var canPop = isDesktopSettings()
      ? (setPageStack.length > 1 || (!!setPageNow && !DESKTOP_TOP_PAGES[setPageNow]))
      : !!setPageStack.length;
    if (!force && canPop) { popSetPage(); return; }
    settingsOpen = false;
    setPageStack = [];
    setPageNow = "";
    if (recordingCmd) recordingCmd = null;
    settingsEl.className = "settings is-hidden";
    settingsEl.setAttribute("aria-hidden", "true");
    syncModalBodyLock();
    write.focus({ preventScroll: true });
  }

  function toggleSettings() {
    if (settingsOpen) closeSettings(true);
    else openSettings();
  }

  function labelOf(id) {
    for (var i = 0; i < COMMANDS.length; i++) if (COMMANDS[i].id === id) return COMMANDS[i].label;
    return id;
  }

  function kmapHint(msg, isError) {
    var el0 = document.getElementById("kmap-hint");
    if (!el0) return;
    el0.textContent = msg || "";
    el0.className = "kmap-hint" + (msg ? (isError ? " is-error" : " is-ok") : "");
  }

  function renderKeymap() {
    var list = document.getElementById("kmap-list");
    if (!list) return;
    var filterEl = document.getElementById("kmap-filter");
    var filter = (filterEl && filterEl.value || "").toLowerCase();
    list.replaceChildren();

    var order = ["文件", "编辑", "视图", "行内", "块", "行"];
    var groups = {};
    for (var i = 0; i < COMMANDS.length; i++) {
      var c = COMMANDS[i];
      if (filter && c.label.toLowerCase().indexOf(filter) < 0 && c.id.toLowerCase().indexOf(filter) < 0) continue;
      (groups[c.group] = groups[c.group] || []).push(c);
    }
    order.forEach(function (g) {
      var items = groups[g];
      if (!items || !items.length) return;
      list.appendChild(el("div", "kmap-group", g));
      items.forEach(function (c) {
        var row = el("div", "kmap-row");
        row.appendChild(el("span", "kmap-label", c.label));
        var acc = state.keymap[c.id] || "";
        var recording = recordingCmd === c.id;
        var keyBtn = el("button", "kmap-key" + (recording ? " is-recording" : ""), recording ? "按下组合键…" : (acc || "未绑定"));
        keyBtn.setAttribute("data-cmd", c.id);
        keyBtn.setAttribute("type", "button");
        row.appendChild(keyBtn);
        var reset = el("button", "kmap-reset", "↺");
        reset.setAttribute("data-reset", c.id);
        reset.setAttribute("type", "button");
        reset.title = "恢复默认";
        row.appendChild(reset);
        list.appendChild(row);
      });
    });
  }

  function saveKeymap() {
    return api("/api/keymap/save", { bindings: state.keymap }).then(function (r) {
      if (r && r.ok) {
        state.keymap = r.bindings || state.keymap;
        rebuildKeyIndex();
        kmapHint("已保存到 " + (r.path || "配置文件"), false);
      } else {
        var msg = (r && r.errors && r.errors.length) ? r.errors.join("；") : (r && r.error) || "保存失败";
        kmapHint(msg, true);
        // Rejected bindings must not linger in the UI: fall back to the server copy.
        api("/api/keymap", {}).then(function (s) {
          if (s && s.bindings) {
            state.keymap = s.bindings;
            rebuildKeyIndex();
            renderKeymap();
          }
        });
      }
      renderKeymap();
      return r;
    });
  }

  function loadKeymapDefaults() {
    return api("/api/keymap", {}).then(function (r) {
      if (r && r.defaults) {
        state.keymapDefaults = r.defaults;
        if (!state.keymap || !Object.keys(state.keymap).length) {
          state.keymap = JSON.parse(JSON.stringify(r.defaults));
          rebuildKeyIndex();
        }
        renderKeymap();
      }
    });
  }

  // A recorded chord replaces the binding for the clicked command.
  document.addEventListener("keydown", function (ev) {
    if (!recordingCmd) return;
    ev.preventDefault();
    ev.stopImmediatePropagation();
    // A chord arrives as several keydowns (one per modifier); wait for the key.
    if (["Control", "Alt", "Shift", "Meta", "AltGraph"].indexOf(ev.key) >= 0) return;
    if (ev.key === "Escape") {
      recordingCmd = null;
      kmapHint("已取消", false);
      renderKeymap();
      return;
    }
    if (ev.key === "Backspace" && !ev.ctrlKey && !ev.altKey && !ev.shiftKey) {
      state.keymap[recordingCmd] = "";
      recordingCmd = null;
      saveKeymap();
      return;
    }
    var acc = accelOf(ev);
    if (!/^(Ctrl|Alt|Shift|Meta)\+/.test(acc)) {
      kmapHint("需要包含 Ctrl / Alt / Shift 之一", true);
      return;
    }
    var conflict = null;
    for (var id in state.keymap) {
      if (Object.prototype.hasOwnProperty.call(state.keymap, id) && id !== recordingCmd && state.keymap[id] === acc) {
        conflict = id;
        break;
      }
    }
    if (conflict) {
      kmapHint(acc + " 已被「" + labelOf(conflict) + "」占用", true);
      return;
    }
    state.keymap[recordingCmd] = acc;
    recordingCmd = null;
    saveKeymap();
  }, true);

  // ----- rich blocks (math, mermaid & code) -----
  //
  // Fenced code, Mermaid diagrams, and display math are painted as real content
  // while the caret is outside them; moving the caret in brings the source lines
  // back. The source lines stay cached so readText() is still lossless.

  var mermaidLoadPromise = null;
  var mermaidSvgCache = Object.create(null);
  var mermaidRenderSeq = 0;
  var mermaidLastThemeKey = "";

  function currentMermaidThemeKey() {
    var dark = document.body.getAttribute("data-theme") === "dark";
    var style = document.documentElement.getAttribute("data-theme-style") || "everforest";
    return (dark ? "dark" : "light") + ":" + style;
  }

  function ensureMermaidLoaded() {
    if (window.mermaid) return Promise.resolve(window.mermaid);
    if (mermaidLoadPromise) return mermaidLoadPromise;
    mermaidLoadPromise = new Promise(function (resolve, reject) {
      var s = document.createElement("script");
      s.src = "/vendor/mermaid.min.js";
      s.async = true;
      s.onload = function () {
        if (window.mermaid) resolve(window.mermaid);
        else { mermaidLoadPromise = null; reject(new Error("mermaid unavailable")); }
      };
      s.onerror = function () {
        mermaidLoadPromise = null;
        reject(new Error("failed to load mermaid.min.js"));
      };
      document.head.appendChild(s);
    });
    return mermaidLoadPromise;
  }

  function configureMermaidTheme(mmd) {
    var key = currentMermaidThemeKey();
    if (key === mermaidLastThemeKey) return key;
    var isDark = document.body.getAttribute("data-theme") === "dark";
    var cs = getComputedStyle(document.body);
    var accent = (cs.getPropertyValue("--accent") || "").trim() || (isDark ? "#60a5fa" : "#2f6feb");
    var bg = (cs.getPropertyValue("--bg") || "").trim() || (isDark ? "#1e2227" : "#ffffff");
    var fg = (cs.getPropertyValue("--fg") || "").trim() || (isDark ? "#e5e7eb" : "#1f2328");
    var line = (cs.getPropertyValue("--line") || "").trim() || (isDark ? "#3b4252" : "#d8dee6");
    try {
      mmd.initialize({
        startOnLoad: false,
        securityLevel: "strict",
        theme: isDark ? "dark" : "default",
        themeVariables: {
          primaryColor: isDark ? "#28303a" : "#f3f6fb",
          primaryTextColor: fg,
          primaryBorderColor: accent,
          lineColor: line,
          secondaryColor: bg,
          tertiaryColor: bg,
          textColor: fg,
          mainBkg: isDark ? "#252b34" : "#f8fafc",
          nodeBorder: accent
        }
      });
      mermaidLastThemeKey = key;
    } catch (e) {}
    return key;
  }

  function renderMermaidInto(box, src) {
    var trimmed = String(src || "").trim();
    box.setAttribute("data-mermaid-src", trimmed);
    if (!trimmed) {
      box.className = "md-mermaid-render is-empty";
      box.textContent = "空 Mermaid 图表（点击输入代码）";
      return;
    }
    var themeKey = currentMermaidThemeKey();
    var cacheKey = themeKey + "\0" + trimmed;
    if (mermaidSvgCache[cacheKey]) {
      box.className = "md-mermaid-render";
      box.innerHTML = mermaidSvgCache[cacheKey];
      return;
    }
    box.className = "md-mermaid-render is-loading";
    box.textContent = "正在渲染 Mermaid 图表…";
    var seq = ++mermaidRenderSeq;
    box.setAttribute("data-mmd-seq", String(seq));
    ensureMermaidLoaded().then(function (mmd) {
      if (!box.isConnected || box.getAttribute("data-mmd-seq") !== String(seq)) return;
      configureMermaidTheme(mmd);
      var id = "mdrs-mmd-" + seq;
      return mmd.render(id, trimmed).then(function (res) {
        if (!box.isConnected || box.getAttribute("data-mmd-seq") !== String(seq)) return;
        var svg = (res && res.svg) ? res.svg : "";
        if (Object.keys(mermaidSvgCache).length > 80) mermaidSvgCache = Object.create(null);
        mermaidSvgCache[cacheKey] = svg;
        box.className = "md-mermaid-render";
        box.innerHTML = svg;
      });
    }).catch(function (err) {
      if (!box.isConnected || box.getAttribute("data-mmd-seq") !== String(seq)) return;
      box.className = "md-mermaid-render is-error";
      box.replaceChildren();
      box.appendChild(el("div", "md-mermaid-err-msg", "Mermaid 语法有误：" + ((err && err.message) || "渲染失败")));
      var pre = document.createElement("pre");
      pre.textContent = trimmed;
      box.appendChild(pre);
    });
  }

  function rerenderMermaidBlocks() {
    mermaidLastThemeKey = "";
    var boxes = write ? write.querySelectorAll(".md-mermaid-render[data-mermaid-src]") : [];
    for (var i = 0; i < boxes.length; i++) {
      renderMermaidInto(boxes[i], boxes[i].getAttribute("data-mermaid-src") || "");
    }
  }

  function renderRichBlock(blk) {
    var isMermaid = blk.kind === "code" && String(blk.lang || "").trim().toLowerCase() === "mermaid";
    var wrap = el("div", "md-render md-render-" + (isMermaid ? "mermaid" : blk.kind));
    wrap.setAttribute("data-start", String(blk.start));
    wrap.setAttribute("data-end", String(blk.end));
    wrap.setAttribute("contenteditable", "false");
    if (blk.kind === "math") {
      var box = el("div", "md-math-render");
      try {
        if (window.katex) {
          box.innerHTML = window.katex.renderToString(blk.text, { displayMode: true, throwOnError: false, strict: false });
        } else {
          box.textContent = blk.text;
        }
      } catch (e) {
        box.textContent = blk.text;
      }
      wrap.appendChild(box);
      return wrap;
    }
    if (isMermaid) {
      var mbox = el("div", "md-mermaid-render");
      wrap.appendChild(mbox);
      renderMermaidInto(mbox, blk.text);
      attachLangTooltip(wrap, blk.start, blk.lang, false);
      return wrap;
    }
    var pre = document.createElement("pre");
    var code = document.createElement("code");
    if (blk.lang) code.className = "language-" + blk.lang;
    if (window.hljs) {
      try {
        var algo = blk.lang && window.hljs.getLanguage(blk.lang) ? blk.lang : null;
        code.innerHTML = algo
          ? window.hljs.highlight(blk.text, { language: algo, ignoreIllegals: true }).value
          : window.hljs.highlightAuto(blk.text).value;
      } catch (e) {
        code.textContent = blk.text;
      }
    } else {
      code.textContent = blk.text;
    }
    pre.appendChild(code);
    wrap.appendChild(pre);
    attachLangTooltip(wrap, blk.start, blk.lang, false);
    return wrap;
  }

  /// Replace math / fence blocks with rendered content and cache their source.
  function decorateRichBlocks(view) {
    var list = view.render_blocks || [];
    for (var i = list.length - 1; i >= 0; i--) {
      var blk = list[i];
      var lines = [];
      for (var n = blk.start; n <= blk.end; n++) {
        var lv = view.lines[n];
        lines.push(lv ? lv.runs.map(function (x) { return x.t; }).join("") : "");
      }
      state.blockLines[blk.start] = lines;
      replaceBlockDom(blk.start, blk.end, renderRichBlock(blk));
    }
  }

  // ----- editing-state syntax highlighting -----
  //
  // Rendered blocks are highlighted as one <pre>; while the caret sits inside a
  // fence we colour the source lines instead. Tokens only wrap the same text, so
  // textContent (and therefore readText) stays byte-identical.

  var FENCE_ONLY_RE = new RegExp("^(" + TICK + "{3,}|~{3,})$");

  function highlightLines(code, lang) {
    if (!window.hljs) return null;
    var html;
    try {
      var known = lang && window.hljs.getLanguage(lang);
      html = known
        ? window.hljs.highlight(code, { language: lang, ignoreIllegals: true }).value
        : window.hljs.highlightAuto(code).value;
    } catch (e) {
      return null;
    }
    var host = document.createElement("div");
    host.innerHTML = html;
    var lines = [[]];
    function walk(node, chain) {
      for (var i = 0; i < node.childNodes.length; i++) {
        var child = node.childNodes[i];
        if (child.nodeType === 3) {
          var parts = child.nodeValue.split("\n");
          for (var p = 0; p < parts.length; p++) {
            if (p > 0) lines.push([]);
            if (!parts[p]) continue;
            var holder = null;
            var top = null;
            for (var c = 0; c < chain.length; c++) {
              var clone = chain[c].cloneNode(false);
              if (!top) top = clone;
              if (holder) holder.appendChild(clone);
              holder = clone;
            }
            var textNode = document.createTextNode(parts[p]);
            if (holder) { holder.appendChild(textNode); lines[lines.length - 1].push(top); }
            else lines[lines.length - 1].push(textNode);
          }
        } else if (child.nodeType === 1) {
          walk(child, chain.concat([child]));
        }
      }
    }
    walk(host, []);
    return lines;
  }

  function applyFenceHighlight(view) {
    var active = view.active;
    var block = null;
    var blocks = view.blocks || [];
    for (var i = 0; i < blocks.length; i++) {
      var b = blocks[i];
      if (b.kind === "fence" && active !== null && active !== undefined && active >= b.start && active <= b.end) {
        block = b;
        break;
      }
    }
    if (!block) return;
    var rows = [];
    for (var n = block.start + 1; n <= block.end; n++) {
      var row = lineRow(domIndexOf(n));
      if (!row) return;
      rows.push(row);
    }
    if (rows.length && FENCE_ONLY_RE.test(rowText(rows[rows.length - 1]).trim())) rows.pop();
    if (!rows.length) return;
    var code = rows.map(function (r) { return rowText(r); }).join("\n");
    var hl = highlightLines(code, block.lang);
    if (hl && hl.length === rows.length) {
      for (var k = 0; k < rows.length; k++) {
        rows[k].replaceChildren.apply(rows[k], hl[k]);
      }
    }
    var first = lineRow(domIndexOf(block.start));
    if (first) attachLangTooltip(first, block.start, block.lang, true);
  }

  function tooltipOf(node) {
    return node && node.closest ? node.closest(".code-tooltip") : null;
  }

  write.addEventListener("mousedown", function (ev) { if (tooltipOf(ev.target)) ev.stopPropagation(); }, true);
  write.addEventListener("click", function (ev) { if (tooltipOf(ev.target)) ev.stopPropagation(); }, true);

  function showLangMenu(input) {
    var tip = input.closest(".code-tooltip");
    if (!tip) return;
    var q = input.value.trim();
    if (CODE_LANGS.indexOf(q) >= 0) q = "";   // full match: offer the whole list
    renderLangMenu(tip, q);
  }

  document.addEventListener("focusin", function (ev) {
    var input = ev.target;
    if (input && input.classList && input.classList.contains("code-lang-input")) {
      input.setAttribute("data-orig-lang", input.value);
      input.removeAttribute("data-cancel-lang");
      showLangMenu(input);
    }
  });

  document.addEventListener("input", function (ev) {
    var input = ev.target;
    if (!input || !input.classList || !input.classList.contains("code-lang-input")) return;
    var q = input.value.trim();
    if (CODE_LANGS.indexOf(q) >= 0) q = "";
    var tip = input.closest(".code-tooltip");
    if (tip) renderLangMenu(tip, q);
  });

  document.addEventListener("mousedown", function (ev) {
    var copyBtn = ev.target.closest && ev.target.closest(".code-copy-btn");
    if (copyBtn) {
      ev.preventDefault();
      ev.stopPropagation();
      var fstart = parseInt(copyBtn.getAttribute("data-fence-start"), 10);
      if (!isNaN(fstart)) copyFenceCode(fstart, copyBtn);
      return;
    }
    var item = ev.target.closest && ev.target.closest(".code-lang-item");
    if (!item) return;
    ev.preventDefault();   // keep focus: the blur would commit the old value first
    var tip = item.closest(".code-tooltip");
    var input = tip && tip.querySelector(".code-lang-input");
    if (!input) return;
    if (state.readonly) { if (typeof showToast === "function") showToast("当前为只读模式"); return; }
    var start = parseInt(input.getAttribute("data-fence-start"), 10);
    input.value = item.getAttribute("data-lang");
    input.setAttribute("data-orig-lang", input.value);
    var menu = tip.querySelector(".code-lang-menu");
    if (menu) menu.className = "code-lang-menu is-hidden";
    if (!isNaN(start)) setFenceLang(start, input.value);
  }, true);

  document.addEventListener("focusout", function (ev) {
    var input = ev.target;
    if (!input || !input.classList || !input.classList.contains("code-lang-input")) return;
    var tip = input.closest(".code-tooltip");
    var menu = tip && tip.querySelector(".code-lang-menu");
    if (menu) menu.className = "code-lang-menu is-hidden";
  });

  document.addEventListener("change", function (ev) {
    var input = ev.target;
    if (!input || !input.classList || !input.classList.contains("code-lang-input")) return;
    if (input.getAttribute("data-cancel-lang") === "1") {
      input.removeAttribute("data-cancel-lang");
      return;
    }
    if (state.readonly) return;
    var start = parseInt(input.getAttribute("data-fence-start"), 10);
    if (!isNaN(start)) setFenceLang(start, input.value);
  });

  document.addEventListener("keydown", function (ev) {
    var input = ev.target;
    if (!input || !input.classList || !input.classList.contains("code-lang-input")) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      var orig = input.getAttribute("data-orig-lang");
      if (orig !== null) input.value = orig;
      input.setAttribute("data-cancel-lang", "1");
      input.blur();
    } else if (ev.key === "Enter") {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      input.blur();
    }
  }, true);

  var CODE_LANGS = ["text", "mermaid", "rust", "javascript", "typescript", "python", "go", "java", "c", "cpp",
    "csharp", "json", "yaml", "toml", "bash", "sql", "html", "css", "http", "diff", "markdown", "xml"];

  /// An editable language chip sits in the block's top-right corner; typing
  /// there rewrites the fence info string.
  function buildLangTooltip(start, lang) {
    var tip = el("div", "code-tooltip");
    tip.setAttribute("contenteditable", "false");
    tip.setAttribute("data-ui", "1");
    var copyBtn = el("button", "code-copy-btn", "复制");
    copyBtn.setAttribute("type", "button");
    copyBtn.setAttribute("data-fence-start", String(start));
    copyBtn.title = "复制代码";
    var input = document.createElement("input");
    input.className = "code-lang-input";
    input.setAttribute("type", "text");
    input.setAttribute("spellcheck", "false");
    input.setAttribute("autocomplete", "off");
    input.setAttribute("placeholder", "语言");
    input.value = lang || "";
    input.setAttribute("data-fence-start", String(start));
    // No list/datalist: Chromium paints its own (sometimes doubled) arrow inside
    // the field, so the candidate menu is drawn here instead.
    var menu = el("div", "code-lang-menu is-hidden");
    tip.appendChild(copyBtn);
    tip.appendChild(input);
    tip.appendChild(menu);
    return tip;
  }

  function copyFenceCode(start, btn) {
    var lines = readText().split("\n");
    var openLine = (lines[start] || "").replace(/^\s*(?:>\s*)*/, "").trim();
    var fm = /^(`{3,}|~{3,})/.exec(openLine);
    var fenceChar = fm ? fm[1].charAt(0) : "`";
    var fenceLen = fm ? fm[1].length : 3;
    var body = [];
    for (var i = start + 1; i < lines.length; i++) {
      var trimmed = lines[i].replace(/^\s*(?:>\s*)*/, "").trim();
      if (trimmed.length >= fenceLen && trimmed.charAt(0) === fenceChar && trimmed.split(fenceChar).join("") === "") break;
      body.push(lines[i]);
    }
    var text = body.join("\n");
    var showCopied = function () {
      btn.textContent = "已复制";
      setTimeout(function () { btn.textContent = "复制"; }, 1200);
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(showCopied).catch(function () {
        copyTextToClipboard(text);
        showCopied();
      });
    } else {
      copyTextToClipboard(text);
      showCopied();
    }
  }

  function renderLangMenu(tip, filter) {
    var menu = tip.querySelector(".code-lang-menu");
    if (!menu) return;
    var q = String(filter || "").trim().toLowerCase();
    menu.replaceChildren();
    var shown = 0;
    for (var i = 0; i < CODE_LANGS.length && shown < 12; i++) {
      var lang = CODE_LANGS[i];
      if (q && lang.toLowerCase().indexOf(q) < 0) continue;
      var item = el("button", "code-lang-item", lang);
      item.setAttribute("type", "button");
      item.setAttribute("data-lang", lang);
      menu.appendChild(item);
      shown += 1;
    }
    if (!shown) menu.appendChild(el("div", "code-lang-empty", "无匹配"));
    var tipRect = tip.getBoundingClientRect();
    var vp = getViewportSize();
    var flipUp = (vp.h - tipRect.bottom) < 200 && tipRect.top > 200;
    menu.className = "code-lang-menu" + (flipUp ? " is-above" : "");
  }

  function attachLangTooltip(container, start, lang, visible) {
    if (!container) return;
    for (var i = 0; i < container.children.length; i++) {
      if (container.children[i].classList.contains("code-tooltip")) {
        container.children[i].remove();
        break;
      }
    }
    var tip = buildLangTooltip(start, lang);
    if (visible) tip.classList.add("is-visible");
    container.appendChild(tip);
  }

  /// Rewrite the fence info string of the block that starts at start.
  function setFenceLang(start, lang) {
    var lines = readText().split("\n");
    var line = lines[start];
    if (line === undefined) return;
    var re = new RegExp("^([ \\t]*)(" + TICK + "{3,}|~{3,})(.*)$");
    var m = re.exec(line);
    if (!m) return;
    var clean = String(lang || "").trim().replace(/\s+/g, " ");
    var next = m[1] + m[2] + clean;
    if (next === line) return;
    var pos = currentSrcPos();
    lines[start] = next;
    submitText(lines.join("\n"), { line: Math.max(start, pos.line), col: pos.col });
  }

  // ----- folder sidebar & quick open -----
  //
  // Notes are plain files in real folders. The server lists a directory (or
  // searches it recursively) and the editor opens the file in place; nothing is
  // imported or copied.

  var filesRoot = document.getElementById("files-root");
  var quickEl = document.getElementById("quick");
  var quickInput = document.getElementById("quick-input");
  var quickList = document.getElementById("quick-list");
  var quickItems = [];
  var quickActive = 0;

  function baseName(p) {
    var s = String(p || "");
    if (s.indexOf("content://") === 0) {
      try { s = decodeURIComponent(s); } catch (e) {}
      var colon = s.lastIndexOf(":");
      if (colon >= 0) {
        s = s.slice(colon + 1);
        var cparts = s.split(/[\\/]/).filter(Boolean);
        return cparts.length ? cparts[cparts.length - 1] : "根目录";
      }
    }
    var parts = s.split(/[\\/]/).filter(Boolean);
    return parts.length ? parts[parts.length - 1] : String(p || "");
  }

  function rememberFolder(dir) {
    state.folder = dir || "";
    try { localStorage.setItem("mdrs.folder", state.folder); } catch (e) {}
  }

  /// Point the file panel at the folder of the open document.
  function normPath(p) {
    return String(p || "").replace(/\\/g, "/").replace(/\/+$/, "");
  }

  /// Extract the tree's root document id (`primary:NOTES`) from a SAF tree URI.
  function treeRootDocId(p) {
    if (!p || p.indexOf("content://") !== 0) return null;
    try {
      var decoded = decodeURIComponent(p);
      var mark = "/tree/";
      var i = decoded.indexOf(mark);
      if (i < 0) return null;
      var rest = decoded.slice(i + mark.length);
      var docIdx = rest.indexOf("/document/");
      return docIdx >= 0 ? rest.slice(0, docIdx) : rest;
    } catch (e) {
      return null;
    }
  }

  /// True when `dir` is the folder the panel shows, or one below it.
  function isUnderRoot(dir) {
    if (!state.folder || !dir) return false;
    if (state.folder.indexOf("content://") === 0 && dir.indexOf("content://") === 0) {
      var rootId = treeRootDocId(state.folder);
      var dirId = docIdOf(dir) || treeRootDocId(dir);
      if (rootId && dirId) {
        return dirId === rootId || dirId.indexOf(rootId + "/") === 0;
      }
    }
    var root = normPath(state.folder).toLowerCase();
    var d = normPath(dir).toLowerCase();
    return d === root || d.indexOf(root + "/") === 0;
  }

  /// Make the file panel contain the document that is open.
  ///
  /// A document outside the folder the panel shows moves the panel to its
  /// parent folder. If the panel already sits at that folder or at one of its
  /// ancestors, the root is left alone and only the path down to the file is
  /// expanded — opening a sibling note should not re-root anything.
  function revealCurrentFile() {
    var path = state.meta && state.meta.path;
    if (!path) return;
    var dir = folderOf(path);
    if (!dir) return;

    if (embedMode) {
      // the picked SAF tree is the only folder we can list; expand inside it
      if (state.folder && isUnderRoot(dir)) expandToCurrent();
      else renderTree();
      return;
    }

    if (!state.folder || !isUnderRoot(dir)) {
      rememberFolder(dir);
      state.treeCache = {};
      state.expanded = {};
      state.expanded[dir] = true;
      loadDir(dir).then(renderTree);
      return;
    }

    var rest = normPath(dir).slice(normPath(state.folder).length).replace(/^\/+/, "");
    if (!rest) {
      renderTree();
      return;
    }
    var sep = state.folder.indexOf("\\") >= 0 ? "\\" : "/";
    var parts = rest.split("/");
    var chain = [];
    var cur = state.folder.replace(/[\/\\]+$/, "");
    for (var i = 0; i < parts.length; i++) {
      cur = cur + sep + parts[i];
      chain.push(cur);
    }
    var j = 0;
    var step = function () {
      if (j >= chain.length) { renderTree(); return; }
      var d = chain[j++];
      state.expanded[d] = true;
      if (state.treeCache[d]) { step(); return; }
      loadDir(d).then(step).catch(function () { renderTree(); });
    };
    step();
  }

  function loadDir(path) {
    var isRoot = !!state.folder && path === state.folder;
    return api("/api/fs/list", { path: path, isRoot: isRoot, includeImages: true }).then(function (r) {
      if (r && !r.error) {
        var listing = { dirs: r.dirs || [], files: r.files || [] };
        state.treeCache[path] = listing;
        // The same folder has several URI spellings (tree-scoped vs direct,
        // different escaping). Cache under the server's canonical identity too,
        // otherwise a refresh lands under one key and the tree reads another —
        // that is what made a deleted row linger.
        if (r.path && r.path !== path) {
          state.treeCache[r.path] = listing;
          state.expanded[r.path] = state.expanded[r.path] || state.expanded[path];
        }
        if (isRoot && write) {
          var brokenImgs = write.querySelectorAll(".md-img-card img");
          for (var bi = 0; bi < brokenImgs.length; bi++) {
            var bImg = brokenImgs[bi];
            if (bImg.complete && bImg.naturalWidth === 0 && !bImg.dataset.retried) {
              bImg.dataset.retried = "1";
              var curSrc = bImg.getAttribute("src") || "";
              if (curSrc.indexOf("/api/asset?") === 0) {
                bImg.src = curSrc + (curSrc.indexOf("&_r=") < 0 ? "&_r=1" : "");
              }
            }
          }
        }
      }
      return r;
    });
  }

  /// The open document, pinned above the tree.
  ///
  /// A note in the app directory is not inside any picked folder, so the tree
  /// alone can never show where the editor is; this block always can.
  function renderCurrentFileBlock() {
    var meta = state.meta || {};
    var shown = readablePath(meta.path);
    if (!shown) return;
    var name = shown.split(/[\\/]/).pop() || "未命名";
    var outside = !!(state.folder && meta.path && !isUnderRoot(folderOf(meta.path)));
    var box = el("button", "files-current");
    box.setAttribute("type", "button");
    box.title = shown + "\n点击定位到文件";
    var top = el("div", "files-current-top");
    top.appendChild(el("div", "files-current-label", "当前文件"));
    if (outside) top.appendChild(el("span", "files-current-ext", "外部文件"));
    box.appendChild(top);
    box.appendChild(el("div", "files-current-name", name));
    var p = el("div", "files-current-path", shown);
    box.appendChild(p);
    box.addEventListener("click", function () {
      revealCurrentFile();
    });
    filesRoot.appendChild(box);
  }

  /// On the phone the picked folder is a SAF tree: expand the directories that
  /// lead to the open document so it is visible (and highlighted) in the list.
  function expandToCurrent() {
    if (!nativeBridge || !nativeBridge.pathChain) { renderTree(); return; }
    var path = state.meta && state.meta.path;
    if (!path || path.indexOf("content://") !== 0) { renderTree(); return; }
    var dirs = [];
    try { dirs = (JSON.parse(nativeBridge.pathChain(path)).dirs) || []; } catch (e) { renderTree(); return; }
    var i = 0;
    var step = function () {
      if (i >= dirs.length) { renderTree(); return; }
      var dir = dirs[i++];
      state.expanded[dir] = true;
      if (state.treeCache[dir]) { step(); return; }
      loadDir(dir).then(step).catch(function () { renderTree(); });
    };
    step();
  }

  /// One row for the open document, for the case the tree cannot show it:
  /// its folder is outside the picked folder (SAF only lists the granted tree)
  /// or no folder is open at all. The panel still contains your file.
  function renderSoloCurrentFile() {
    var meta = state.meta || {};
    if (!meta.path) return false;
    var shown = readablePath(meta.path);
    var name = shown.split(/[\\/]/).pop() || "未命名";
    if (state.treeFilter && !matchesTextOrPinyin(name, state.treeFilter)) return false;
    var row = treeRow("tree-row tree-file is-current", TREE_ICON_FILE, name, 6);
    row.setAttribute("data-file", meta.path);
    row.title = shown;
    filesRoot.appendChild(row);
    return true;
  }

  /// Compare two note paths the way the pin list has to: slashes are unified
  /// (a pin written on one platform still matches the same file) and case is
  /// ignored, which is what Windows does anyway.
  function pinPathNorm(p) {
    return String(p || "").replace(/\\/g, "/").replace(/\/+$/, "");
  }

  function isPinnedPath(path) {
    var want = pinPathNorm(path).toLowerCase();
    if (!want) return false;
    for (var i = 0; i < (state.pins || []).length; i++) {
      if (pinPathNorm(state.pins[i].path).toLowerCase() === want) return true;
    }
    return false;
  }

  /// Pin or unpin one path; the server answers with the whole list.
  function setPinned(path, pinned) {
    return api("/api/pin", { path: path, pinned: !!pinned }).then(function (r) {
      if (r && r.pins) {
        state.pins = r.pins;
        renderTree();
      }
      if (r && r.error) showToast("置顶失败：" + r.error);
      return r;
    });
  }

  /// Show a folder in the panel: root the tree there when it sits outside it.
  function openFolderInTree(dir) {
    if (!dir) return;
    if (!isUnderRoot(dir)) {
      rememberFolder(dir);
      state.treeCache = {};
      state.expanded = {};
      state.expanded[dir] = true;
      loadDir(dir).then(renderTree);
      return;
    }
    state.expanded[dir] = true;
    if (!state.treeCache[dir]) loadDir(dir).then(renderTree);
    else renderTree();
  }

  /// The pinned notes, directly under the current-file block.
  ///
  /// A pin is an absolute path, so it may point outside the folder the panel
  /// shows — that is the point: the notes you keep coming back to stay on top
  /// no matter which folder is open.
  function renderPinnedBlock() {
    if (!state.pins || !state.pins.length) return;
    var box = el("div", "files-pinned");
    box.appendChild(el("div", "files-pinned-label", "置顶"));
    state.pins.forEach(function (pin) {
      var wrap = el("div", "tree-file-wrap files-pin-wrap" + (pin.exists ? "" : " is-missing"));
      var row = treeRow("tree-row tree-file", pin.isDir ? TREE_ICON_FOLDER : TREE_ICON_FILE, pin.name, 6);
      row.setAttribute("data-pin", pin.path);
      row.title = pin.path + (pin.exists ? "" : "\n（已不存在，点 ✕ 取消置顶）");
      var actions = el("span", "tree-actions");
      var un = el("button", "tree-act", "✕");
      un.setAttribute("type", "button");
      un.setAttribute("data-unpin", pin.path);
      un.title = "取消置顶";
      actions.appendChild(un);
      wrap.appendChild(row);
      wrap.appendChild(actions);
      box.appendChild(wrap);
    });
    filesRoot.appendChild(box);
  }

  function renderTree() {
    if (!filesRoot) return;
    filesRoot.replaceChildren();
    renderCurrentFileBlock();
    renderPinnedBlock();
    if (!state.folder) {
      if (state.recent && state.recent.length) {
        filesRoot.appendChild(el("div", "files-root-name", "最近打开"));
        state.recent.forEach(function (p) {
          var name = readablePath(p).split(/[\\/]/).pop() || p;
          if (state.treeFilter && !matchesTextOrPinyin(name, state.treeFilter)) return;
          var row = treeRow("tree-row tree-file", TREE_ICON_FILE, name, 6);
          row.title = readablePath(p);
          row.addEventListener("click", function () {
            closeSidebarOnMobile();
            openPath(p);
          });
          filesRoot.appendChild(row);
        });
      } else if (!renderSoloCurrentFile()) {
        filesRoot.appendChild(el("div", "files-empty", embedMode
          ? "还没有打开文件夹，点上方「文件夹」选一个目录"
          : "还没有打开文件夹，可以点上方「打开文件夹」，或用 Ctrl+P 搜索"));
      }
      return;
    }
    var rootHead = el("div", "files-root-head");
    var head = el("div", "files-root-name", baseName(state.folder));
    head.title = state.folder;
    rootHead.appendChild(head);
    var rootActs = el("div", "files-root-acts");
    var refreshBtn = el("button", "files-root-act");
    refreshBtn.setAttribute("type", "button");
    refreshBtn.title = "刷新目录";
    refreshBtn.setAttribute("aria-label", "刷新目录");
    refreshBtn.innerHTML = '<svg viewBox="0 0 16 16"><path d="M13 8a5 5 0 1 1-1.3-3.3L13 6"/><path d="M13 3v3h-3"/></svg>';
    refreshBtn.addEventListener("click", function (ev) {
      ev.stopPropagation();
      var root = state.folder;
      state.treeCache = {};
      if (!root) return;
      state.expanded[root] = true;
      loadDir(root).then(renderTree);
    });
    var collapseBtn = el("button", "files-root-act");
    collapseBtn.setAttribute("type", "button");
    collapseBtn.title = "全部折叠";
    collapseBtn.setAttribute("aria-label", "全部折叠");
    collapseBtn.innerHTML = '<svg viewBox="0 0 16 16"><path d="M4.5 6l3.5-3.2L11.5 6M4.5 10l3.5 3.2L11.5 10"/></svg>';
    collapseBtn.addEventListener("click", function (ev) {
      ev.stopPropagation();
      state.expanded = {};
      if (state.folder) state.expanded[state.folder] = true;
      renderTree();
    });
    rootActs.appendChild(refreshBtn);
    rootActs.appendChild(collapseBtn);
    rootHead.appendChild(rootActs);
    filesRoot.appendChild(rootHead);
    renderDir(state.folder, 0);
    if (state.treeFilter && !filesRoot.querySelector(".tree-row[data-file], .tree-row[data-dir]")) {
      filesRoot.appendChild(el("div", "files-empty", "没有匹配「" + state.treeFilter + "」的文件"));
    }
  }

  /// Turn the document identity into something a person can read.
  ///
  /// Android hands the SAF URI over as the document path:
  ///   content://com.android.externalstorage.documents/tree/primary%3AREADNOTE
  ///     /document/primary%3AREADNOTE%2F%E7%AC%AC%E4%B8%80%E7%AB%A0%2Fnote.md
  /// which is correct but unreadable, and a shell-side patch would have to be
  /// repeated on every reply (edit responses come straight from the engine).
  /// Doing it here covers boot, open, save, edit and undo at once.
  function readablePath(p) {
    if (!p) return "";
    if (!embedMode) return p;   // desktop paths are already readable as-is
    if (p.indexOf("content://") !== 0) {
      var m = /[\\/]files[\\/](?:notes[\\/])?(.+)$/.exec(p);
      if (m) return "内部笔记/" + m[1];
      return p;
    }
    try {
      var decoded = decodeURIComponent(p);
      var i = decoded.lastIndexOf("/document/");
      if (i >= 0) decoded = decoded.slice(i + "/document/".length);
      var colon = decoded.indexOf(":");
      if (colon >= 0) decoded = decoded.slice(colon + 1);
      return decoded || p;
    } catch (e) {
      return p;
    }
  }

  /// The SAF document id (`primary:NOTES/chapter/note.md`) used to compare a
  /// tree row with the open document; null when the path is not a SAF URI.
  function docIdOf(p) {
    if (!p || p.indexOf("content://") !== 0) return null;
    try {
      var decoded = decodeURIComponent(p);
      var i = decoded.lastIndexOf("/document/");
      if (i < 0) return null;
      return decoded.slice(i + "/document/".length);
    } catch (e) {
      return null;
    }
  }

  /// A row is "the open document" when the document id matches. The same file
  /// arrives as `…/tree/x/document/y` when opened from this tree but as
  /// `…/document/y` when the system picker opened it, so comparing raw URIs
  /// silently lost the highlight.
  function isCurrentFile(f) {
    var meta = state.meta || {};
    if (!meta.path) return false;
    var currentId = meta.docId || docIdOf(meta.path);
    if (currentId && f.docId) return currentId === f.docId;
    return String(meta.path).replace(/\\/g, "/").toLowerCase() ===
      String(f.path || "").replace(/\\/g, "/").toLowerCase();
  }

  // Tree icons: a folder that reflects its open/closed state, and a document.
  // Static markup written once here; rows carry only the label as text.
  var TREE_ICON_FOLDER =
    '<svg viewBox="0 0 16 16"><path d="M2 4.4A1.4 1.4 0 0 1 3.4 3h3.1l1.5 1.5h4.6A1.4 1.4 0 0 1 14 5.9v6.7A1.4 1.4 0 0 1 12.6 14H3.4A1.4 1.4 0 0 1 2 12.6V4.4Z"/></svg>';
  var TREE_ICON_FOLDER_OPEN =
    '<svg viewBox="0 0 16 16"><path d="M2 6.6h11.3l-1.32 5.3a1.4 1.4 0 0 1-1.36 1.1H4.1a1.4 1.4 0 0 1-1.36-1.1L1.6 6.6Z"/><path d="M2 6.6V4.6A1.1 1.1 0 0 1 3.1 3.5h3l1.4 1.4h3.9A1.1 1.1 0 0 1 12.5 6v.6"/></svg>';
  var TREE_ICON_FILE =
    '<svg viewBox="0 0 16 16"><path d="M4.4 2.5h4.3L12 5.8v7.7a1 1 0 0 1-1 1H4.4a1 1 0 0 1-1-1V3.5a1 1 0 0 1 1-1Z"/><path d="M8.6 2.6v3.2h3.2"/></svg>';
  var TREE_ICON_IMAGE =
    '<svg viewBox="0 0 16 16"><rect x="2.2" y="2.8" width="11.6" height="10.4" rx="1.6"/><circle cx="5.6" cy="6.1" r="1.1"/><path d="m3 11.4 3.1-3.1 2.2 2.2 1.8-1.8 2.9 2.7"/></svg>';

  function isImagePath(p) {
    return /\.(png|jpe?g|gif|webp|svg|bmp)$/i.test(String(p || ""));
  }

  /// One tree row: icon + label. The path stays in data-*/title, so every
  /// click, drag and context handler keeps working off the row element.
  function treeRow(cls, icon, label, pad) {
    var row = el("button", cls);
    row.setAttribute("type", "button");
    var box = el("span", "tree-icon");
    box.innerHTML = icon;
    row.appendChild(box);
    row.appendChild(el("span", "tree-name", label));
    if (typeof pad === "number") row.style.paddingLeft = pad + "px";
    return row;
  }

  /// True when this folder (or anything below it we have loaded) matches the
  /// filter, so a deep hit keeps its ancestors on screen.
  function dirMatches(path, q) {
    var cache = state.treeCache[path];
    if (!cache) return false;
    var i;
    for (i = 0; i < cache.files.length; i++) {
      if (matchesTextOrPinyin(cache.files[i].name, q)) return true;
    }
    for (i = 0; i < cache.dirs.length; i++) {
      if (matchesTextOrPinyin(cache.dirs[i].name, q)) return true;
      if (dirMatches(cache.dirs[i].path, q)) return true;
    }
    return false;
  }

  // A filter has to look inside folders that were never opened; load them one
  // at a time and re-render, so a deep hit keeps its ancestors on screen.
  var filterLoading = {};
  function ensureLoaded(path) {
    if (filterLoading[path] || state.treeCache[path]) return;
    filterLoading[path] = true;
    loadDir(path).then(function (r) {
      delete filterLoading[path];
      if (r && !r.error && state.treeFilter) renderTree();
    }).catch(function () { delete filterLoading[path]; });
  }

  /// Order a listing for display. Name compares in the user's language, time
  /// is newest first; entries without a timestamp (SAF listings) fall back to
  /// name so the order stays stable.
  function sortEntries(list) {
    var by = state.sortBy;
    var copy = list.slice();
    copy.sort(function (a, b) {
      if (by === "time") {
        var ta = Number(a.modified) || 0, tb = Number(b.modified) || 0;
        if (ta !== tb) return tb - ta;
        return String(a.name).localeCompare(String(b.name), "zh");
      }
      var cmp = String(a.name).localeCompare(String(b.name), "zh", { numeric: true });
      return by === "name-desc" ? -cmp : cmp;
    });
    return copy;
  }

  /// Paint one folder's children into `parent` (the tree root by default).
  ///
  /// The optional container is what lets a folder be opened *while a drag is in
  /// flight*: re-rendering the whole tree would throw away the element being
  /// dragged, and the browser cancels a drag whose source left the document.
  function renderDir(path, depth, parent) {
    var cache = state.treeCache[path];
    if (!cache) return;
    parent = parent || filesRoot;
    var q = state.treeFilter;
    cache = { dirs: sortEntries(cache.dirs), files: sortEntries(cache.files) };
    var expanded = !!state.expanded[path];
    cache.dirs.forEach(function (d) {
      if (q && !dirMatches(d.path, q) && !matchesTextOrPinyin(d.name, q)) {
        ensureLoaded(d.path);   // it may hold a match we have not seen yet
        return;
      }
      var open = expandedMap(d.path) || (q && dirMatches(d.path, q));
      var row = treeRow("tree-row" + (open ? " is-open" : ""),
        open ? TREE_ICON_FOLDER_OPEN : TREE_ICON_FOLDER, d.name, 6 + depth * 12);
      row.setAttribute("data-dir", d.path);
      row.setAttribute("draggable", "true");
      var wrap = el("div", "tree-file-wrap");
      var actions = el("span", "tree-actions");
      var more = el("button", "tree-act", "\u22EF");    // ⋯
      more.setAttribute("type", "button");
      more.setAttribute("data-more", d.path);
      more.title = "更多";
      actions.appendChild(more);
      wrap.appendChild(row);
      wrap.appendChild(actions);
      parent.appendChild(wrap);
      if (open) {
        if (!state.treeCache[d.path]) loadDir(d.path).then(renderTree);
        else renderDir(d.path, depth + 1, parent);
      }
    });
    cache.files.forEach(function (f) {
      if (q && !matchesTextOrPinyin(f.name, q)) return;
      var isImg = !!f.is_image || isImagePath(f.path);
      var current = !isImg && isCurrentFile(f);
      var wrap = el("div", "tree-file-wrap" + (current ? " is-current" : ""));
      var row = treeRow(
        "tree-row tree-file" + (isImg ? " tree-image" : "") + (current ? " is-current" : ""),
        isImg ? TREE_ICON_IMAGE : TREE_ICON_FILE,
        f.name,
        6 + depth * 12
      );
      row.setAttribute("data-file", f.path);
      if (isImg) row.setAttribute("data-image", "1");
      row.setAttribute("draggable", "true");
      row.title = f.path;
      var actions = el("span", "tree-actions");
      var renBtn = el("button", "tree-act", "✎");
      renBtn.setAttribute("type", "button");
      renBtn.setAttribute("data-rename", f.path);
      renBtn.title = "重命名";
      var delBtn = el("button", "tree-act", "✕");
      delBtn.setAttribute("type", "button");
      delBtn.setAttribute("data-delete", f.path);
      delBtn.title = "删除";
      actions.appendChild(renBtn);
      actions.appendChild(delBtn);
      wrap.appendChild(row);
      wrap.appendChild(actions);
      parent.appendChild(wrap);
    });
  }

  function expandedMap(path) {
    return !!state.expanded[path];
  }

  function openFolderPath(dir) {
    if (!dir) return Promise.resolve(null);
    rememberFolder(dir);
    state.treeCache = {};
    state.expanded = {};
    state.expanded[dir] = true;
    return loadDir(dir).then(function (r) {
      if (r && r.error) { showToast("打开失败：" + r.error); rememberFolder(""); }
      renderTree();
      if (typeof syncDocInlineTitle === "function") syncDocInlineTitle();
      return r;
    });
  }

  function openFolder() {
    if (nativeBridge && nativeBridge.pickFolder) {
      nativeBridge.pickFolder();
      return;
    }
    var suggested = state.folder || (state.meta && state.meta.path ? state.meta.path.replace(/[\\/][^\\/]*$/, "") : "");
    pickNativeDialog(
      "/api/dialog/open-folder",
      { dir: suggested || "" },
      { title: "打开文件夹", label: "文件夹路径", value: suggested || "", placeholder: "文件夹完整路径", confirmLabel: "打开" }
    ).then(function (dir) {
      if (!dir) return;
      openFolderPath(dir);
    });
  }

  window.__dianmoOpenDropped = function (path, isDir) {
    if (!path) return;
    if (isDir) {
      if (sidebar && sidebar.className.indexOf("is-hidden") >= 0) toggleSidebar();
      openPanel("files");
      openFolderPath(path);
    } else if (isImagePath(path)) {
      if (state.readonly) { showToast("当前为只读模式"); return; }
      api("/api/image/import-path", {
        path: path,
        saveMode: pasteCfg.saveMode,
        saveDir: pasteCfg.saveDir,
        workspaceRoot: state.folder || "",
        linkStyle: pasteCfg.linkStyle
      }).then(function (r) {
        if (!r || r.error) {
          showToast("图片插入失败：" + ((r && r.error) || "未知错误"));
          return;
        }
        insertMultiline(r.markdown || ("![](" + r.url + ")"));
        showToast("已插入图片 " + (r.fileName || baseName(path)));
      });
    } else {
      openPath(path);
    }
  };

  window.__dianmoDragHover = function (on) {
    document.body.classList.toggle("is-file-drag-over", !!on);
  };

  function openPath(path) {
    clearTimeout(autosaveTimer);
    if (state.table) {
      return new Promise(function (resolve) {
        commitTable({ then: function () { resolve(openPath(path)); }, keepCaret: true });
      });
    }
    var myEpoch = ++docEpoch;
    var doOpen = function () {
      if (myEpoch !== docEpoch) return false;
      editSeq += 1;
      return api("/api/open", { path: path }).then(function (r) {
        if (myEpoch !== docEpoch) return false;
        if (!r || r.error) { alert("打开失败：" + ((r && r.error) || "未知错误")); return false; }
        if (typeof r.text === "string") setDocLinesFromText(r.text);
        paint(r.view);
        paintMeta(r.view, r.state);
        setCaret(0, 0);
        closeQuick();
        // the panel must contain the document that just became current
        revealCurrentFile();
        return true;
      });
    };
    if (state.meta && state.meta.dirty && state.meta.path && state.autosave) {
      return api("/api/save", { path: state.meta.path }).then(function (sr) {
        if (sr && sr.error) {
          alert("保存失败：" + sr.error);
          return false;
        }
        return doOpen();
      });
    }
    return doOpen();
  }

  /// Create a note or a folder in the folder the panel is showing.
  function createEntry(kind) {
    var base = state.folder || (state.meta && state.meta.path ? folderOf(state.meta.path) : "");
    if (!base) {
      openFolder();
      return;
    }
    var isDir = kind === "dir";
    showInputDialog({
      title: isDir ? "新建文件夹" : "新建笔记",
      label: isDir ? "文件夹名称" : "笔记文件名",
      value: isDir ? "新建文件夹" : "未命名笔记.md",
      confirmLabel: "创建"
    }).then(function (name) {
      if (!name) return;
      api("/api/fs/new", { dir: base, name: name, kind: isDir ? "dir" : "file" }).then(function (r) {
        if (!r || r.error) {
          alert("创建失败：" + ((r && r.error) || "未知错误"));
          return;
        }
        if (isDir) {
          state.expanded[base] = true;
          refreshFolder(base);
          return;
        }
        // the new note appears in its folder first, then opens
        refreshFolder(base).then(function () { openPath(r.path); });
      });
    });
  }

  /// "新建" asks first: a note or a folder?
  function openNewMenu(anchor) {
    if (!state.folder) {
      openFolder();
      return;
    }
    var box = anchor && anchor.getBoundingClientRect ? anchor.getBoundingClientRect() : null;
    var x = box ? box.left : 40;
    var y = box ? box.bottom + 6 : 90;
    showCtxMenu(x, y, [
      ["新建笔记", function () { createEntry("file"); }],
      ["新建文件夹", function () { createEntry("dir"); }]
    ]);
  }

  function applyFileRenameState(oldPath, r) {
    if (r && r.state) {
      paintMeta(state.view, r.state);
      if (r.tabs && typeof renderTabs === "function") renderTabs(r.tabs);
    } else if (state.meta && state.meta.path === oldPath && r && r.path) {
      paintMeta(state.view, { path: r.path, dirty: state.meta.dirty, docId: docIdOf(r.path) });
    }
  }

  function applyFileDeleteState(targetPath, r) {
    if (r && r.state) {
      paintMeta(state.view, r.state);
      if (r.tabs && typeof renderTabs === "function") renderTabs(r.tabs);
    } else if (state.meta && state.meta.path && (state.meta.path === targetPath || isSubtreePath(state.meta.path, targetPath))) {
      paintMeta(state.view, { path: "", dirty: true, docId: null });
    }
  }

  function isSubtreePath(candidate, rootPath) {
    if (!candidate || !rootPath) return false;
    if (candidate === rootPath) return true;
    var cid = docIdOf(candidate), rid = docIdOf(rootPath);
    if (cid && rid) return cid.indexOf(rid + "/") === 0;
    var cn = normPath(candidate).toLowerCase(), rn = normPath(rootPath).toLowerCase();
    return cn.indexOf(rn + "/") === 0;
  }

  function renameFileEntry(oldPath) {
    var oldName = baseName(oldPath);
    showInputDialog({
      title: "重命名文件",
      label: "新名称",
      value: oldName,
      confirmLabel: "重命名"
    }).then(function (nextName) {
      if (!nextName || nextName === oldName) return;
      api("/api/fs/rename", { path: oldPath, name: nextName }).then(function (r) {
        if (!r || r.error) {
          alert("重命名失败：" + ((r && r.error) || "未知错误"));
          return;
        }
        applyFileRenameState(oldPath, r);
        refreshFolder(folderOf(oldPath));
      });
    });
  }

  function deleteFileEntry(targetPath) {
    var name = baseName(targetPath);
    var msg = "删除「" + name + "」？会移到应用回收站，可手动找回。";
    showConfirmDialog({ title: "删除确认", body: msg, confirmLabel: "删除", danger: true }).then(function (ok) {
      if (!ok) return;
      api("/api/fs/delete", { path: targetPath }).then(function (r) {
        if (!r || r.error) {
          showToast("删除失败：" + ((r && r.error) || "未知错误"));
          return;
        }
        applyFileDeleteState(targetPath, r);
        refreshFolder(folderOf(targetPath));
      });
    });
  }

  // --- quick open & ICU pinyin search ---

  var PY_COLLATOR = (function () {
    try { return new Intl.Collator("zh-Hans-CN-u-co-pinyin", { sensitivity: "base" }); }
    catch (e) { return null; }
  })();
  var PY_TABLE = (
    "a:阿,ai:哀,an:安,ang:肮,ao:凹," +
    "ba:八,bai:掰,ban:班,bang:帮,bao:包,bei:杯,ben:奔,beng:崩,bi:逼,bian:边,biao:标,bie:憋,bin:宾,bing:冰,bo:波,bu:不," +
    "ca:擦,cai:猜,can:餐,cang:仓,cao:操,ce:册,cen:岑,ceng:层,cha:叉,chai:拆,chan:搀,chang:昌,chao:超,che:车,chen:尘,cheng:撑,chi:吃,chong:充,chou:抽,chu:出,chuai:揣,chuan:川,chuang:窗,chui:吹,chun:春,chuo:戳,ci:词,cong:匆,cou:凑,cu:粗,cuan:蹿,cui:催,cun:村,cuo:搓," +
    "da:搭,dai:呆,dan:单,dang:当,dao:刀,de:德,deng:登,di:低,dian:颠,diao:刁,die:爹,ding:丁,diu:丢,dong:东,dou:都,du:督,duan:端,dui:堆,dun:吨,duo:多," +
    "e:鹅,ei:诶,en:恩,er:儿," +
    "fa:发,fan:帆,fang:方,fei:飞,fen:分,feng:风,fo:仏,fou:否,fu:夫," +
    "ga:嘎,gai:该,gan:干,gang:刚,gao:高,ge:哥,gei:给,gen:根,geng:更,gong:工,gou:勾,gu:姑,gua:瓜,guai:乖,guan:关,guang:光,gui:归,gun:滚,guo:锅," +
    "ha:哈,hai:嗨,han:憨,hang:夯,hao:蒿,he:喝,hei:黑,hen:痕,heng:哼,hong:轰,hou:猴,hu:呼,hua:花,huai:怀,huan:欢,huang:荒,hui:灰,hun:昏,huo:豁," +
    "ji:机,jia:加,jian:尖,jiang:江,jiao:交,jie:阶,jin:巾,jing:京,jiong:炯,jiu:究,ju:居,juan:捐,jue:撅,jun:君," +
    "ka:咖,kai:开,kan:刊,kang:康,kao:尻,ke:科,ken:肯,keng:坑,kong:空,kou:抠,ku:枯,kua:夸,kuai:块,kuan:宽,kuang:筐,kui:亏,kun:昆,kuo:扩," +
    "la:拉,lai:来,lan:兰,lang:狼,lao:捞,le:勒,lei:雷,leng:棱,li:离,lia:俩,lian:连,liang:良,liao:聊,lie:列,lin:林,ling:灵,liu:溜,long:龙,lou:楼,lu:噜,lv:驴,luan:乱,lve:略,lun:论,luo:罗," +
    "ma:妈,mai:埋,man:满,mang:忙,mao:猫,me:么,mei:没,men:门,meng:蒙,mi:咪,mian:眠,miao:苗,mie:灭,min:民,ming:名,miu:谬,mo:摸,mou:谋,mu:木," +
    "na:拿,nai:乃,nan:南,nang:囊,nao:挠,ne:呢,nei:内,nen:嫩,neng:能,ni:妮,nian:年,niang:娘,niao:鸟,nie:捏,nin:您,ning:宁,niu:牛,nong:农,nou:耨,nu:奴,nv:女,nuan:暖,nve:虐,nuo:挪," +
    "o:哦,ou:欧," +
    "pa:趴,pai:拍,pan:潘,pang:胖,pao:抛,pei:呸,pen:喷,peng:烹,pi:批,pian:偏,piao:飘,pie:撇,pin:拼,ping:平,po:坡,pou:剖,pu:扑," +
    "qi:七,qia:掐,qian:千,qiang:枪,qiao:敲,qie:切,qin:亲,qing:青,qiong:穷,qiu:秋,qu:区,quan:圈,que:缺,qun:群," +
    "ran:然,rang:嚷,rao:饶,re:惹,ren:人,reng:扔,ri:日,rong:容,rou:柔,ru:如,ruan:软,rui:瑞,run:润,ruo:若," +
    "sa:撒,sai:腮,san:三,sang:桑,sao:骚,se:色,sen:森,seng:僧,sha:沙,shai:筛,shan:山,shang:商,shao:烧,she:奢,shei:谁,shen:申,sheng:升,shi:师,shou:收,shu:书,shua:刷,shuai:衰,shuan:栓,shuang:双,shui:水,shun:顺,shuo:说,si:司,song:松,sou:搜,su:苏,suan:酸,sui:虽,sun:孙,suo:缩," +
    "ta:他,tai:胎,tan:摊,tang:汤,tao:涛,te:特,teng:疼,ti:梯,tian:天,tiao:挑,tie:贴,ting:厅,tong:通,tou:偷,tu:突,tuan:湍,tui:推,tun:吞,tuo:拖," +
    "wa:挖,wai:歪,wan:弯,wang:汪,wei:威,wen:温,weng:翁,wo:窝,wu:乌," +
    "xi:西,xia:瞎,xian:先,xiang:香,xiao:肖,xie:些,xin:心,xing:星,xiong:凶,xiu:休,xu:虚,xuan:宣,xue:薛,xun:勋," +
    "ya:压,yan:烟,yang:央,yao:腰,ye:耶,yi:一,yin:音,ying:英,yo:哟,yong:拥,you:优,yu:淤,yuan:渊,yue:约,yun:晕," +
    "za:砸,zai:灾,zan:簪,zang:脏,zao:遭,ze:则,zei:贼,zen:怎,zeng:增,zha:渣,zhai:摘,zhan:占,zhang:张,zhao:招,zhe:遮,zhen:真,zheng:争,zhi:之,zhong:中,zhou:周,zhu:朱,zhua:抓,zhuai:拽,zhuan:专,zhuang:装,zhui:追,zhun:准,zhuo:桌,zi:资,zong:宗,zou:邹,zu:租,zuan:钻,zui:嘴,zun:尊,zuo:作"
  ).split(",").map(function (p) { var kv = p.split(":"); return [kv[0], kv[1]]; });
  var pyCharCache = Object.create(null);
  var pyStrCache = Object.create(null);

  function charPinyin(ch) {
    var code = ch.charCodeAt(0);
    if (code < 0x4e00 || code > 0x9fff || !PY_COLLATOR) return "";
    if (pyCharCache[ch] !== undefined) return pyCharCache[ch];
    var lo = 0, hi = PY_TABLE.length - 1, ans = -1;
    while (lo <= hi) {
      var mid = (lo + hi) >> 1;
      if (PY_COLLATOR.compare(PY_TABLE[mid][1], ch) <= 0) {
        ans = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    var out = ans >= 0 ? PY_TABLE[ans][0] : "";
    pyCharCache[ch] = out;
    return out;
  }

  function pinyinForms(text) {
    var key = String(text || "");
    if (pyStrCache[key]) return pyStrCache[key];
    var full = "";
    var initials = "";
    for (var i = 0; i < key.length; i++) {
      var ch = key[i];
      var py = charPinyin(ch);
      if (py) {
        full += py;
        initials += py[0];
      } else {
        var low = ch.toLowerCase();
        full += low;
        if ((low >= "a" && low <= "z") || (low >= "0" && low <= "9")) initials += low;
      }
    }
    var res = { full: full, initials: initials };
    if (Object.keys(pyStrCache).length > 4000) pyStrCache = Object.create(null);
    pyStrCache[key] = res;
    return res;
  }

  function matchesTextOrPinyin(text, q) {
    if (!q) return true;
    var low = String(text || "").toLowerCase();
    var needle = String(q).toLowerCase();
    if (low.indexOf(needle) >= 0) return true;
    if (/^[a-z0-9\s._-]+$/.test(needle)) {
      var compact = needle.replace(/\s+/g, "");
      var forms = pinyinForms(text);
      if (forms.initials.indexOf(compact) >= 0 || forms.full.indexOf(compact) >= 0) return true;
    }
    return false;
  }

  function fuzzyScore(haystack, needle) {
    var h = haystack.toLowerCase();
    var n = needle.toLowerCase();
    if (!n) return 1;
    var hi = 0;
    var score = 0;
    for (var i = 0; i < n.length; i++) {
      var at = h.indexOf(n[i], hi);
      if (at < 0) return -1;
      score += at === hi ? 3 : 1;
      hi = at + 1;
    }
    return score - h.length * 0.01;
  }

  function pinyinScore(haystack, needle) {
    var direct = fuzzyScore(haystack, needle);
    if (!needle) return direct;
    var n = needle.toLowerCase().replace(/\s+/g, "");
    if (!/^[a-z0-9]+$/.test(n)) return direct;
    var forms = pinyinForms(haystack);
    var best = direct;
    if (forms.initials) {
      var si = fuzzyScore(forms.initials, n);
      if (si >= 0) best = Math.max(best, si + (forms.initials.indexOf(n) === 0 ? 4 : 1.5));
    }
    if (forms.full) {
      var sf = fuzzyScore(forms.full, n);
      if (sf >= 0) best = Math.max(best, sf + (forms.full.indexOf(n) === 0 ? 3 : 0.5));
    }
    return best;
  }

  function renderQuick() {
    var q = quickInput.value.trim();
    // Score the file name first (with Mandarin full-pinyin & initials support):
    // matching the whole path lets unrelated notes win on scattered letters.
    var scored = quickItems
      .map(function (f) {
        var byName = pinyinScore(f.name, q);
        var byPath = pinyinScore(f.path, q);
        return { f: f, s: Math.max(byName * 2, byPath) };
      })
      .filter(function (x) { return x.s >= 0; })
      .sort(function (a, b) { return b.s - a.s; })
      .slice(0, 60);
    quickList.replaceChildren();
    quickActive = Math.max(0, Math.min(quickActive, Math.max(0, scored.length - 1)));
    scored.forEach(function (x, idx) {
      var row = el("button", "quick-row" + (idx === quickActive ? " is-active" : ""), x.f.name);
      row.appendChild(el("span", "quick-path", x.f.path));
      row.setAttribute("data-path", x.f.path);
      row.setAttribute("type", "button");
      quickList.appendChild(row);
    });
    if (!scored.length) quickList.appendChild(el("div", "quick-empty", "没有匹配的文件"));
    var activeEl = quickList.querySelector(".quick-row.is-active");
    if (activeEl && activeEl.scrollIntoView) activeEl.scrollIntoView({ block: "nearest" });
  }

  function openQuick() {
    var base = state.folder || (state.meta && state.meta.path ? state.meta.path.replace(/[\\/][^\\/]*$/, "") : "");
    if (!base) { openFolder(); return; }
    quickEl.className = "quick";
    quickEl.setAttribute("aria-hidden", "false");
    syncModalBodyLock();
    quickInput.value = "";
    quickActive = 0;
    quickList.replaceChildren(el("div", "quick-empty", "搜索中…"));
    quickInput.focus();
    api("/api/fs/find", { path: base, q: "", limit: 1000 }).then(function (r) {
      quickItems = (r && r.files) || [];
      renderQuick();
    });
  }

  function closeQuick() {
    if (!quickEl || quickEl.classList.contains("is-hidden")) return;
    quickEl.className = "quick is-hidden";
    quickEl.setAttribute("aria-hidden", "true");
    syncModalBodyLock();
    write.focus({ preventScroll: true });
  }

  function chooseQuick() {
    var row = quickList.querySelector(".quick-row.is-active") || quickList.querySelector(".quick-row");
    if (!row) return;
    openPath(row.getAttribute("data-path"));
  }

  // --- focus / typewriter ---

  function setModeClass(cls, on) {
    var list = document.body.className.split(/\s+/).filter(function (c) { return c && c !== cls; });
    if (on) list.push(cls);
    document.body.className = list.join(" ");
  }

  function syncModeButtons() {
    var fBtn = document.getElementById("btn-focus");
    if (fBtn) fBtn.className = "status-btn icon-only" + (state.focus ? " is-on" : "");
    var rBtn = document.getElementById("btn-readonly");
    if (rBtn) rBtn.className = "status-btn icon-only" + (state.readonly ? " is-on" : "");
  }

  function toggleFocusMode() {
    state.focus = !state.focus;
    setModeClass("focus-mode", state.focus);
    syncModeButtons();
    try { localStorage.setItem("mdrs.focus", state.focus ? "1" : "0"); } catch (e) {}
  }

  /// Typewriter mode used to only add bottom padding, which changed nothing
  /// visible. It now keeps the caret's line near the vertical centre.
  function applyTypewriter() {
    if (!state.typewriter) return;
    var row = write.querySelector(".md-line.is-active");
    if (!row) return;
    var box = scroller.getBoundingClientRect();
    var rect = row.getBoundingClientRect();
    var want = box.top + box.height * 0.42;
    var delta = rect.top - want;
    if (Math.abs(delta) > 20) scroller.scrollTop += delta;
  }

  /// Read-only: the page still renders, scrolls and can be searched, but the
  /// editor stops accepting input. Dropping contenteditable is the guard that
  /// matters — it stops composition, pasting and every key that would have
  /// changed the text.
  function applyReadonly() {
    if (!write) return;
    if (state.readonly && state.table) commitTable({ keepCaret: false });
    write.setAttribute("contenteditable", state.readonly ? "false" : "true");
    var cells = write.querySelectorAll(".md-table-grid [contenteditable]");
    for (var i = 0; i < cells.length; i++) {
      cells[i].setAttribute("contenteditable", state.readonly ? "false" : "true");
    }
    document.body.classList.toggle("is-readonly", state.readonly);
    var optRo = document.getElementById("opt-readonly");
    if (optRo) optRo.checked = !!state.readonly;
    syncModeButtons();
  }

  function setReadonly(on, quiet) {
    state.readonly = !!on;
    applyReadonly();
    try { localStorage.setItem("mdrs.readonly", state.readonly ? "1" : "0"); } catch (e) {}
    if (!quiet && typeof showToast === "function") {
      showToast(state.readonly ? "已开启只读模式（点击底栏锁图标或设置中关闭）" : "已退出只读模式");
    }
    if (typeof syncDocInlineTitle === "function") syncDocInlineTitle();
  }

  function toggleReadonly() {
    setReadonly(!state.readonly, false);
  }

  // ----- wiring -----

  outlineEl.addEventListener("click", function (ev) {
    var allBtn = ev.target.closest(".outline-all");
    if (allBtn && lastOutlineView && lastOutlineView.outline) {
      var action = allBtn.getAttribute("data-action");
      var keys = outlineHeadingKeys(lastOutlineView.outline);
      if (action === "collapse") {
        for (var i = 0; i < lastOutlineView.outline.length; i++) {
          if (i + 1 < lastOutlineView.outline.length && lastOutlineView.outline[i + 1].level > lastOutlineView.outline[i].level) {
            collapsedOutline[keys[i]] = true;
          }
        }
      } else {
        collapsedOutline = {};
      }
      renderOutline(lastOutlineView);
      return;
    }
    var tog = ev.target.closest(".outline-toggle");
    if (tog) {
      ev.stopPropagation();
      var row = tog.closest(".outline-row");
      var key = row && row.getAttribute("data-key");
      if (key) {
        if (collapsedOutline[key]) delete collapsedOutline[key];
        else collapsedOutline[key] = true;
        if (lastOutlineView) renderOutline(lastOutlineView);
      }
      return;
    }
    var btn = ev.target.closest(".outline-item");
    if (!btn) return;
    closeSidebarOnMobile();
    jumpTo(parseInt(btn.getAttribute("data-line"), 10), 0, false, true);
  });

  resultsEl.addEventListener("click", function (ev) {
    var btn = ev.target.closest(".result");
    if (!btn || !btn.getAttribute("data-line")) return;
    closeSidebarOnMobile();
    var line = parseInt(btn.getAttribute("data-line"), 10);
    var col = parseInt(btn.getAttribute("data-col"), 10) || 0;
    var path = btn.getAttribute("data-path");
    if (path) openPathAt(path, line, col);
    else jumpTo(line, col, false, true);
  });

  qInput.addEventListener("compositionstart", function () { searchComposing = true; });
  qInput.addEventListener("compositionend", function () {
    searchComposing = false;
    scheduleSearchPanel();
  });
  qInput.addEventListener("input", function () {
    syncSearchClearBtn();
    if (searchComposing) return;
    scheduleSearchPanel();
  });
  if (searchClearBtn) {
    searchClearBtn.addEventListener("click", function () {
      if (searchDebounceTimer) {
        clearTimeout(searchDebounceTimer);
        searchDebounceTimer = 0;
      }
      searchReqSeq++;
      qInput.value = "";
      syncSearchClearBtn();
      setSearchSummary("");
      resultsEl.replaceChildren();
      qInput.focus();
    });
  }
  ["opt-case", "opt-word", "opt-regex"].forEach(function (id) {
    var box = document.getElementById(id);
    if (!box) return;
    box.addEventListener("change", function () {
      syncSearchChips();
      searchPanel();
    });
  });
  syncSearchChips();
  syncSearchClearBtn();
  qInput.addEventListener("keydown", function (ev) {
    if (ev.key === "Enter") {
      ev.preventDefault();
      findNext(ev.shiftKey ? -1 : 1);
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      qInput.blur();
      write.focus({ preventScroll: true });
    }
  });
  document.getElementById("btn-replace").addEventListener("click", replaceAll);

  var searchScopeBox = document.getElementById("search-scope");
  if (searchScopeBox) {
    searchScopeBox.addEventListener("click", function (ev) {
      var btn = ev.target.closest && ev.target.closest("button[data-scope]");
      if (!btn) return;
      searchScope = btn.getAttribute("data-scope") === "all" ? "all" : "doc";
      syncSearchScopeUi();
      searchPanel();
    });
  }
  syncSearchScopeUi();

  // ----- drag a file onto a folder to move it -----

  // ----- drag to move (mouse and touch) -----

  var draggingPath = "";
  var touchHoldAt = 0;

  /// The folder a drop target stands for: a directory row, or the tree header
  /// (which means "the root of the folder the panel is showing").
  function dirOfDropNode(node) {
    if (!node || !node.closest) return "";
    var head = node.closest(".files-root-name");
    if (head && state.folder) return state.folder;
    var row = node.closest(".tree-row");
    if (!row || row.classList.contains("tree-file")) return "";
    return row.getAttribute("data-dir") || row.title || "";
  }

  /// Highlight the folder under the pointer (cleared when there is none).
  function markDropTarget(node) {
    if (!filesRoot) return;
    var marked = filesRoot.querySelectorAll(".is-drop-target");
    for (var i = 0; i < marked.length; i++) marked[i].classList.remove("is-drop-target");
    var dir = dirOfDropNode(node);
    if (!dir || !node) return;
    var row = node.closest(".tree-row") || node.closest(".files-root-name");
    if (row) row.classList.add("is-drop-target");
  }

  // ----- hover a collapsed folder to open it while dragging -----
  //
  // Dropping a note into a closed folder used to be a dead end: the row only
  // opened on a click, which ends the drag. Hovering it for 600 ms opens it.
  // The children are spliced in below the folder's own row (renderDir with an
  // explicit container) instead of re-rendering the tree, because taking the
  // element a drag started on out of the document cancels the drag.

  var HOVER_OPEN_MS = 600;
  var hoverOpenTimer = 0;
  var hoverOpenDir = "";

  function cancelHoverOpen() {
    if (hoverOpenTimer) {
      clearTimeout(hoverOpenTimer);
      hoverOpenTimer = 0;
    }
    hoverOpenDir = "";
  }

  /// The row element of one folder, or null when it is not on screen.
  function treeDirRow(dir) {
    if (!filesRoot) return null;
    var rows = filesRoot.querySelectorAll(".tree-row[data-dir]");
    for (var i = 0; i < rows.length; i++) {
      if (rows[i].getAttribute("data-dir") === dir) return rows[i];
    }
    return null;
  }

  /// Open one folder where it stands: flip the flag, paint its children under
  /// its row. Used by the drag hover; a click still goes through renderTree.
  function openFolderInPlace(dir) {
    state.expanded[dir] = true;
    var row = treeDirRow(dir);
    if (!row || row.className.indexOf("is-open") >= 0) {
      if (row) return;                       // already open: nothing to add
      if (!state.treeCache[dir]) loadDir(dir).then(renderTree);
      else renderTree();
      return;
    }
    if (!state.treeCache[dir]) {
      loadDir(dir).then(function () {
        if (state.expanded[dir]) openFolderInPlace(dir);
      });
      return;
    }
    var icon = row.querySelector(".tree-icon");
    row.classList.add("is-open");
    if (icon) icon.innerHTML = TREE_ICON_FOLDER_OPEN;
    var pad = parseFloat(row.style.paddingLeft || "6");
    var depth = Math.max(0, Math.round((pad - 6) / 12));
    var wrap = row.parentNode;
    var host = wrap ? wrap.parentNode : null;
    if (!host) return;
    var frag = document.createDocumentFragment();
    renderDir(dir, depth + 1, frag);
    host.insertBefore(frag, wrap.nextSibling);
  }

  /// Arm the 600 ms timer for the collapsed folder under `node`.
  function scheduleHoverOpen(node) {
    var dir = dirOfDropNode(node);
    var row = node && node.closest ? node.closest(".tree-row") : null;
    var shownOpen = !!row && row.className.indexOf("is-open") >= 0;
    if (!dir || shownOpen || state.expanded[dir]) {
      cancelHoverOpen();
      return;
    }
    if (dir === hoverOpenDir && hoverOpenTimer) return;   // already armed for it
    cancelHoverOpen();
    hoverOpenDir = dir;
    hoverOpenTimer = setTimeout(function () {
      hoverOpenTimer = 0;
      var target = hoverOpenDir;
      hoverOpenDir = "";
      if (!target || state.expanded[target]) return;
      openFolderInPlace(target);
    }, HOVER_OPEN_MS);
  }

  /// Move an entry and refresh only the two folders involved.
  function moveEntryTo(srcPath, targetDir) {
    if (!srcPath || !targetDir || srcPath === targetDir) return;
    api("/api/fs/move", { path: srcPath, dir: targetDir }).then(function (r) {
      if (!r || r.error) {
        alert("移动失败：" + ((r && r.error) || "未知错误"));
        return;
      }
      var from = folderOf(srcPath);
      refreshFolder(targetDir);
      if (from && from !== targetDir) refreshFolder(from);
      if (r.path && state.meta && state.meta.path === srcPath) {
        paintMeta(state.view, { path: r.path, dirty: state.meta.dirty, docId: docIdOf(r.path) });
      }
    });
  }

  if (filesRoot) {
    filesRoot.addEventListener("dragstart", function (ev) {
      var row = ev.target.closest && ev.target.closest(".tree-row");
      if (!row) return;
      var path = row.getAttribute("data-file") || row.getAttribute("data-dir") || row.title || "";
      if (!path) return;
      draggingPath = path;
      try { ev.dataTransfer.setData("text/plain", path); } catch (e) {}
      if (ev.dataTransfer) ev.dataTransfer.effectAllowed = "move";
      row.classList.add("is-dragging");
    });

    filesRoot.addEventListener("dragover", function (ev) {
      if (!draggingPath) return;
      if (!dirOfDropNode(ev.target)) {
        cancelHoverOpen();
        return;
      }
      ev.preventDefault();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
      markDropTarget(ev.target);
      scheduleHoverOpen(ev.target);
    });

    filesRoot.addEventListener("dragleave", function () {
      markDropTarget(null);
      cancelHoverOpen();
    });

    filesRoot.addEventListener("drop", function (ev) {
      cancelHoverOpen();
      var dir = dirOfDropNode(ev.target);
      markDropTarget(null);
      var moving = draggingPath;
      draggingPath = "";
      if (!dir || !moving) return;
      ev.preventDefault();
      moveEntryTo(moving, dir);
    });

    filesRoot.addEventListener("dragend", function () {
      draggingPath = "";
      cancelHoverOpen();
      var marked = filesRoot.querySelectorAll(".is-dragging, .is-drop-target");
      for (var i = 0; i < marked.length; i++) marked[i].classList.remove("is-dragging", "is-drop-target");
    });
  }

  // The phone has no HTML5 drag: press a row for ~460 ms, then drag it onto a
  // folder and release. The floating chip is only created once the finger moves
  // at least DRAG_MOVE px, and scroll/cancel/blur/tab-switch listeners always
  // purge any lingering chip in capture phase.
  (function installTouchDrag() {
    if (!filesRoot) return;
    var HOLD = 460;
    var SLOP = 8;
    var DRAG_MOVE = 10;
    var timer = 0;
    var drag = null;
    var filesPanel = document.getElementById("panel-files");

    function clearMarks() {
      var nodes = filesRoot.querySelectorAll(".is-dragging, .is-drop-target");
      for (var i = 0; i < nodes.length; i++) nodes[i].classList.remove("is-dragging", "is-drop-target");
    }

    function stop() {
      clearTimeout(timer);
      timer = 0;
      cancelHoverOpen();
      var chips = document.querySelectorAll(".drag-ghost");
      for (var i = 0; i < chips.length; i++) {
        if (chips[i].parentNode) chips[i].parentNode.removeChild(chips[i]);
      }
      clearMarks();
      document.body.classList.remove("is-tree-dragging");
      drag = null;
    }

    stopTreeDrag = stop;

    function begin(x, y, row, path) {
      stop();
      drag = { path: path, row: row, startX: x, startY: y, ghost: null, moved: false };
      touchHoldAt = Date.now();
      document.body.classList.add("is-tree-dragging");
      row.classList.add("is-dragging");
      if (navigator.vibrate) {
        try { navigator.vibrate(12); } catch (e) {}
      }
    }

    function finish(point) {
      if (!drag) return;
      var moving = drag.path;
      var row = drag.row;
      var moved = drag.moved;
      var x = point ? point.clientX : drag.startX;
      var y = point ? point.clientY : drag.startY;
      var dir = "";
      try {
        if (moved && point) {
          var hit = document.elementFromPoint(x, y);
          dir = dirOfDropNode(hit);
        }
      } catch (e) {
        dir = "";
      } finally {
        stop();
      }
      if (moved) {
        if (dir) moveEntryTo(moving, dir);
        return;
      }
      if (point && row) showTreeMenu(x, y, row);
    }

    filesRoot.addEventListener("touchstart", function (ev) {
      if (ev.touches.length !== 1) {
        stop();
        return;
      }
      if (ev.target.closest && ev.target.closest(".tree-act")) return;
      var row = ev.target.closest && ev.target.closest(".tree-row");
      if (!row) return;
      var path = row.getAttribute("data-file") || row.getAttribute("data-dir") || "";
      if (!path) return;
      var t = ev.touches[0];
      var sx = t.clientX, sy = t.clientY;
      var still = true;
      clearTimeout(timer);
      timer = setTimeout(function () {
        timer = 0;
        if (!still) return;
        begin(sx, sy, row, path);
      }, HOLD);
      var cancelOnMove = function (mv) {
        if (mv.touches && mv.touches.length !== 1) {
          still = false;
          clearTimeout(timer);
          timer = 0;
          filesRoot.removeEventListener("touchmove", cancelOnMove);
          return;
        }
        var p = mv.touches && mv.touches[0];
        if (!p) return;
        if (Math.abs(p.clientX - sx) > SLOP || Math.abs(p.clientY - sy) > SLOP) {
          still = false;
          clearTimeout(timer);
          timer = 0;
          filesRoot.removeEventListener("touchmove", cancelOnMove);
        }
      };
      filesRoot.addEventListener("touchmove", cancelOnMove, { passive: true });
      filesRoot.addEventListener("touchend", function up() {
        still = false;
        clearTimeout(timer);
        timer = 0;
        filesRoot.removeEventListener("touchmove", cancelOnMove);
        filesRoot.removeEventListener("touchend", up);
      }, { once: true });
      filesRoot.addEventListener("touchcancel", function cancel() {
        still = false;
        clearTimeout(timer);
        timer = 0;
        filesRoot.removeEventListener("touchmove", cancelOnMove);
        filesRoot.removeEventListener("touchcancel", cancel);
      }, { once: true });
    }, { passive: true });

    var onScrollAbort = function () {
      if (!drag) {
        clearTimeout(timer);
        timer = 0;
      }
    };
    filesRoot.addEventListener("scroll", onScrollAbort, { passive: true, capture: true });
    if (filesPanel) filesPanel.addEventListener("scroll", onScrollAbort, { passive: true, capture: true });

    filesRoot.addEventListener("contextmenu", function (ev) {
      if (drag || (touchHoldAt && Date.now() - touchHoldAt < 900)) {
        ev.preventDefault();
        return;
      }
      clearTimeout(timer);
      timer = 0;
    });

    document.addEventListener("touchmove", function (ev) {
      if (!drag) return;
      if (ev.touches && ev.touches.length !== 1) {
        stop();
        return;
      }
      var p = ev.touches && ev.touches[0];
      if (!p) return;
      if (!drag.moved) {
        var dx = p.clientX - drag.startX;
        var dy = p.clientY - drag.startY;
        if ((dx * dx + dy * dy) < (DRAG_MOVE * DRAG_MOVE)) return;
        drag.moved = true;
        var labelEl = drag.row.querySelector(".tree-name");
        var label = labelEl ? labelEl.textContent.trim() : drag.row.textContent.trim();
        var ghost = el("div", "drag-ghost", label);
        document.body.appendChild(ghost);
        drag.ghost = ghost;
        document.body.classList.add("is-tree-dragging");
      }
      if (ev.cancelable) ev.preventDefault();
      if (drag.ghost) {
        drag.ghost.style.left = p.clientX + "px";
        drag.ghost.style.top = p.clientY + "px";
      }
      var hit = document.elementFromPoint(p.clientX, p.clientY);
      markDropTarget(hit);
      scheduleHoverOpen(hit);
    }, { passive: false });

    window.addEventListener("touchend", function (ev) {
      finish(ev.changedTouches && ev.changedTouches[0]);
    }, { capture: true });

    window.addEventListener("touchcancel", function () {
      stop();
    }, { capture: true });

    document.addEventListener("visibilitychange", stop);
    window.addEventListener("blur", stop);
  })();

  // ----- trash panel -----

  /// "2026-12-02" — a date is all the trash list needs, and it lines up.
  function trashDate(stamp) {
    var d = new Date(Number(stamp) * 1000);
    if (!d || isNaN(d.getTime())) return "";
    var pad = function (n) { return n < 10 ? "0" + n : String(n); };
    return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate());
  }

  function loadTrash() {
    var box = document.getElementById("trash-list");
    var badgeEl = document.getElementById("trash-count-badge");
    var emptyAction = document.getElementById("btn-empty-trash");
    if (!box) return;
    box.replaceChildren(el("div", "kmap-hint", "加载中…"));
    api("/api/trash", {}).then(function (r) {
      box.replaceChildren();
      var list = (r && r.items) || [];
      if (badgeEl) badgeEl.textContent = list.length ? (list.length + " 项") : "空";
      if (emptyAction) emptyAction.classList.toggle("is-hidden", !list.length);
      if (!list.length) {
        box.appendChild(renderDataEmpty(
          '<path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14"/>',
          "回收站为空",
          "删除的笔记会暂存于此"
        ));
        return;
      }
      var card = el("div", "set-card");
      list.forEach(function (item) {
        var row = el("div", "data-row");
        var main = el("div", "data-row-main");
        main.appendChild(el("div", "data-row-title", item.name));
        var when = item.time ? trashDate(item.time) : "";
        if (when) main.appendChild(el("div", "data-row-sub", "删除于 " + when));
        row.appendChild(main);
        if (item.time) row.title = new Date(item.time * 1000).toLocaleString();
        var back = el("button", "data-action-btn", "恢复");
        back.setAttribute("type", "button");
        back.addEventListener("click", function () {
          var dir = state.folder || "";
          if (!dir) { alert("先在侧栏打开一个文件夹，恢复到这个目录"); return; }
          api("/api/trash/restore", { path: item.path, dir: dir }).then(function (res) {
            if (res && res.error) { alert(res.error); return; }
            loadTrash();
            refreshFolder(dir);
            if (typeof showToast === "function") showToast("已恢复 " + item.name);
          });
        });
        row.appendChild(back);
        card.appendChild(row);
      });
      box.appendChild(card);
    });
  }

  var emptyBtn = document.getElementById("btn-empty-trash");
  if (emptyBtn) {
    emptyBtn.addEventListener("click", function () {
      showConfirmDialog({ title: "清空回收站", body: "永久删除回收站里的全部内容？此操作无法撤销。", confirmLabel: "永久删除", danger: true }).then(function (ok) {
        if (!ok) return;
        api("/api/trash/empty", {}).then(function (r) {
          loadTrash();
          if (r && typeof r.removed === "number" && typeof showToast === "function") {
            showToast("已永久删除 " + r.removed + " 项");
          }
        });
      });
    });
  }

  // ----- file tree: create / rename / delete -----

  var treeMenu = document.getElementById("tree-menu");

  function hideTreeMenu() {
    if (treeMenu) {
      treeMenu.className = "ctx-menu is-hidden";
      treeMenu.setAttribute("aria-hidden", "true");
    }
  }

  /// Re-read one directory after a create/rename/delete.
  ///
  /// On the phone `dir` is derived from a `content://…/document/…` URI, which
  /// is not a directory URI at all, so asking for it returned nothing and the
  /// tree kept showing the old state. There the whole tree is cheap: drop the
  /// cache and re-expand to the open document.
  /// Re-read one folder after a change and re-render the tree.
  ///
  /// Only that folder's cache entry is dropped, so the rest of the tree (which
  /// folders are open, what they contain) stays exactly as it was. Reloading
  /// everything from the root after each create/rename/delete looked like the
  /// panel "re-opening" the directory.
  function refreshFolder(dir) {
    if (!dir) {
      renderTree();
      return Promise.resolve();
    }
    // drop every spelling of this folder, not just the one we were handed
    var id = docIdOf(dir);
    Object.keys(state.treeCache).forEach(function (k) {
      if (k === dir || (id && docIdOf(k) === id)) delete state.treeCache[k];
    });
    return loadDir(dir).then(function (r) {
      if (!r || r.error) { renderTree(); return; }
      state.expanded[dir] = true;
      renderTree();
    });
  }

  function parentOf(path) {
    return String(path || "").replace(/[\\/][^\\/]*$/, "");
  }

  /// The folder that contains `filePath`, as an identity the tree can list.
  ///
  /// For SAF (`content://…/tree/<tree>/document/primary:A/B/file.md`) the parent
  /// is another document URI, which plain string trimming cannot build; for
  /// ordinary paths it is simply the parent directory.
  function folderOf(filePath) {
    var p = String(filePath || "");
    if (p.indexOf("content://") !== 0) return parentOf(p);
    try {
      var decoded = decodeURIComponent(p);
      var mark = "/document/";
      var i = decoded.lastIndexOf(mark);
      if (i < 0) return "";
      var prefix = decoded.slice(0, i + mark.length);
      var id = decoded.slice(i + mark.length);
      var cut = id.lastIndexOf("/");
      if (cut < 0) return "";
      var parentId = id.slice(0, cut);
      if (state.folder && treeRootDocId(state.folder) === parentId) {
        return state.folder;
      }
      return prefix + encodeURIComponent(parentId);
    } catch (e) {
      return "";
    }
  }

  function showTreeMenu(x, y, row) {
    if (!treeMenu) return;
    // rows carry the path either in data-* or (after the tree rewrite) in title
    var pathAttr = row ? (row.getAttribute("data-dir") || row.getAttribute("data-file") || row.title || "") : "";
    var isDirRow = !!row && !row.classList.contains("tree-file");
    var fileAttr = isDirRow ? "" : pathAttr;
    var targetDir = isDirRow ? pathAttr : (fileAttr ? folderOf(fileAttr) : state.folder);
    if (!targetDir) return;

    var items = [];
    items.push(["新建笔记", function () {
      showInputDialog({
        title: "新建笔记",
        label: "笔记名称",
        value: "未命名",
        confirmLabel: "创建"
      }).then(function (name) {
        if (!name) return;
        api("/api/fs/new", { dir: targetDir, name: name, kind: "file" }).then(function (r) {
          if (r && r.error) { alert(r.error); return; }
          refreshFolder(targetDir).then(function () { if (r && r.path) openPath(r.path); });
        });
      });
    }]);
    items.push(["新建文件夹", function () {
      showInputDialog({
        title: "新建文件夹",
        label: "文件夹名称",
        value: "新建文件夹",
        confirmLabel: "创建"
      }).then(function (name) {
        if (!name) return;
        api("/api/fs/new", { dir: targetDir, name: name, kind: "dir" }).then(function (r) {
          if (r && r.error) { alert(r.error); return; }
          refreshFolder(targetDir);
        });
      });
    }]);
    /// Drop every cached listing and expanded flag below a folder that moved/renamed/deleted.
    var forgetSubtree = function (oldPath) {
      Object.keys(state.treeCache).forEach(function (k) {
        if (isSubtreePath(k, oldPath)) delete state.treeCache[k];
      });
      Object.keys(state.expanded).forEach(function (k) {
        if (isSubtreePath(k, oldPath)) delete state.expanded[k];
      });
    };

    items.push([isPinnedPath(pathAttr) ? "取消置顶" : "置顶", function () {
      setPinned(pathAttr, !isPinnedPath(pathAttr));
    }]);

    if (isDirRow) {
      var dirLeaf = baseName(pathAttr);
      items.push(["重命名文件夹", function () {
        showInputDialog({
          title: "重命名文件夹",
          label: "新名称",
          value: dirLeaf,
          confirmLabel: "重命名"
        }).then(function (name) {
          if (!name || name === dirLeaf) return;
          api("/api/fs/rename", { path: pathAttr, name: name }).then(function (r) {
            if (r && r.error) { alert("重命名失败：" + r.error); return; }
            forgetSubtree(pathAttr);
            if (r && r.state) {
              paintMeta(state.view, r.state);
              if (r.tabs && typeof renderTabs === "function") renderTabs(r.tabs);
            }
            refreshFolder(folderOf(pathAttr));
          });
        });
      }]);
      items.push(["删除文件夹", function () {
        var holdsCurrent = state.meta && state.meta.path && isSubtreePath(state.meta.path, pathAttr);
        var warn = embedMode
          ? (holdsCurrent ? "\n其中的笔记也会被永久删除，无法撤销。" : "\n此操作无法撤销。")
          : (holdsCurrent ? "\n其中的笔记也会一起移入回收站。" : "");
        var msg = "删除「" + dirLeaf + "」？会移到应用回收站，可手动找回。" + warn;
        showConfirmDialog({ title: "删除文件夹", body: msg, confirmLabel: "删除", danger: true }).then(function (ok) {
          if (!ok) return;
          api("/api/fs/delete", { path: pathAttr }).then(function (r) {
            if (r && r.error) { showToast("删除失败：" + r.error); return; }
            forgetSubtree(pathAttr);
            applyFileDeleteState(pathAttr, r);
            refreshFolder(folderOf(pathAttr));
          });
        });
      }]);
    }

    if (fileAttr) {
      var leaf = baseName(fileAttr);
      if (isImagePath(fileAttr)) {
        items.push(["预览图片", function () { openImagePreview(fileAttr); }]);
        items.push(["跳转到引用笔记", function () { jumpToImageRef(fileAttr); }]);
        items.push(["插入到当前笔记", function () { insertImageRef(fileAttr); }]);
      }
      items.push(["重命名", function () {
        showInputDialog({
          title: "重命名",
          label: "新名称",
          value: leaf,
          confirmLabel: "重命名"
        }).then(function (name) {
          if (!name || name === leaf) return;
          api("/api/fs/rename", { path: fileAttr, name: name }).then(function (r) {
            if (r && r.error) { showToast(r.error); return; }
            applyFileRenameState(fileAttr, r);
            refreshFolder(folderOf(fileAttr));
          });
        });
      }]);
      items.push([embedMode ? "删除" : "删除到回收站", function () {
        var msg = "删除「" + leaf + "」？会移到应用回收站，可手动找回。";
        showConfirmDialog({ title: "删除确认", body: msg, confirmLabel: "删除", danger: true }).then(function (ok) {
          if (!ok) return;
          api("/api/fs/delete", { path: fileAttr }).then(function (r) {
            if (r && r.error) { showToast(r.error); return; }
            applyFileDeleteState(fileAttr, r);
            refreshFolder(folderOf(fileAttr));
          });
        });
      }]);
    }

    showCtxMenu(x, y, items);
  }

  /// Fill and place the small context menu with a list of [label, action].
  function showCtxMenu(x, y, items) {
    if (!treeMenu) return;
    treeMenu.replaceChildren();
    items.forEach(function (item) {
      var btn = el("button", "ctx-item", item[0]);
      btn.setAttribute("type", "button");
      btn.addEventListener("click", function () {
        hideTreeMenu();
        item[1]();
      });
      treeMenu.appendChild(btn);
    });
    positionFloatingMenu(treeMenu, x, y);
  }

  if (filesRoot) {
    filesRoot.addEventListener("contextmenu", function (ev) {
      ev.preventDefault();
      // A touch hold already opened this menu (or lifted the row for a move);
      // the browser's echo arrives ~100 ms later and must be swallowed.
      if (touchHoldAt && Date.now() - touchHoldAt < 900) return;
      showTreeMenu(ev.clientX, ev.clientY, ev.target.closest && ev.target.closest(".tree-row"));
    });
  }
  document.addEventListener("click", function (ev) {
    if (treeMenu && !treeMenu.contains(ev.target)) hideTreeMenu();
  });

  // ----- document tabs -----

  var docEnterTimer = 0;

  function refreshView(r) {
    if (!r || !r.view) return;
    docEpoch += 1;
    editSeq += 1;
    if (typeof r.text === "string") setDocLinesFromText(r.text);
    paint(r.view);
    if (!prefersReducedMotion()) {
      var ditEl = document.getElementById("doc-inline-title");
      write.classList.remove("is-doc-enter");
      void write.offsetWidth;
      write.classList.add("is-doc-enter");
      if (ditEl && !ditEl.classList.contains("is-hidden")) {
        ditEl.classList.remove("is-doc-enter");
        void ditEl.offsetWidth;
        ditEl.classList.add("is-doc-enter");
      }
      clearTimeout(docEnterTimer);
      docEnterTimer = setTimeout(function () {
        write.classList.remove("is-doc-enter");
        if (ditEl) ditEl.classList.remove("is-doc-enter");
      }, 320);
    }
    paintMeta(r.view, r.state);
    loadRecent();
    revealCurrentFile();
    setCaret(0, 0);
  }

  // Switching tabs repaints everything, so an open table editor has to land
  // first — otherwise its uncommitted cells vanish with the old DOM.
  function selectTab(index) {
    if (state.table) { commitTable({ then: function () { selectTab(index); }, keepCaret: true }); return; }
    clearTimeout(autosaveTimer);
    var myEpoch = ++docEpoch;
    editSeq += 1;
    api("/api/tab/select", { index: index }).then(function (r) {
      if (myEpoch !== docEpoch) return;
      refreshView(r);
    });
  }

  function closeTab(index) {
    if (state.table) { commitTable({ then: function () { closeTab(index); }, keepCaret: true }); return; }
    clearTimeout(autosaveTimer);
    var myEpoch = ++docEpoch;
    editSeq += 1;
    api("/api/tab/close", { index: index }).then(function (r) {
      if (myEpoch !== docEpoch) return;
      refreshView(r);
    });
  }

  function newTab() {
    if (state.table) { commitTable({ then: newTab, keepCaret: true }); return; }
    clearTimeout(autosaveTimer);
    var myEpoch = ++docEpoch;
    editSeq += 1;
    api("/api/tab/new", { path: "" }).then(function (r) {
      if (myEpoch !== docEpoch) return;
      refreshView(r);
    });
  }

  var welcomeHeroEl = document.getElementById("welcome-hero");
  var welcomeHeroDismissed = false;
  var docInlineTitleEl = document.getElementById("doc-inline-title");
  var docInlineInputEl = document.getElementById("doc-inline-input");
  var docInlineOrigPath = "";
  var docInlineOrigStem = "";
  var docInlineOrigExt = ".md";
  var docInlineComposing = false;
  var docInlineBusy = false;
  var docInlineCancelled = false;

  function isWelcomeDoc() {
    if (embedMode) return false;
    var p = state.meta && state.meta.path ? state.meta.path : "";
    return baseName(p) === "欢迎使用点墨.md";
  }

  function autoSizeInlineTitle() {
    if (!docInlineInputEl || !docInlineTitleEl || docInlineTitleEl.classList.contains("is-hidden")) return;
    docInlineInputEl.style.height = "auto";
    if (docInlineInputEl.scrollHeight > 0) {
      docInlineInputEl.style.height = docInlineInputEl.scrollHeight + "px";
    }
  }

  function syncDocInlineTitle() {
    if (!docInlineTitleEl || !docInlineInputEl) return;
    var welcomeVisible = !welcomeHeroDismissed && isWelcomeDoc();
    if (welcomeVisible) {
      docInlineTitleEl.classList.add("is-hidden");
      return;
    }
    var p = state.meta && state.meta.path ? state.meta.path : "";
    var leaf = p ? baseName(p) : "";
    var stem = leaf || "未命名";
    var ext = ".md";
    if (leaf) {
      var m = /\.(md|markdown|mdown|txt)$/i.exec(leaf);
      if (m) {
        stem = leaf.slice(0, -m[0].length) || leaf;
        ext = m[0];
      } else {
        ext = "";
      }
    }
    var canEdit = !state.readonly && (!!p || (!embedMode && !!state.folder));
    var pathChanged = p !== docInlineOrigPath;
    if (pathChanged || document.activeElement !== docInlineInputEl) {
      docInlineInputEl.value = stem;
    }
    docInlineOrigPath = p;
    docInlineOrigStem = stem;
    docInlineOrigExt = ext;
    docInlineInputEl.readOnly = !canEdit;
    docInlineTitleEl.classList.toggle("is-readonly", !canEdit);
    docInlineTitleEl.title = p
      ? (readablePath(p) + (canEdit ? "（点击可直接修改文件名）" : ""))
      : (canEdit ? "点击输入文件名以保存" : "保存笔记后可直接重命名");
    docInlineTitleEl.classList.remove("is-hidden");
    autoSizeInlineTitle();
  }

  function commitInlineTitleRename(focusEditorAfter) {
    if (!docInlineInputEl || docInlineBusy) return;
    var nextStem = String(docInlineInputEl.value || "").replace(/[\r\n]+/g, "").trim();
    if (!nextStem || nextStem === docInlineOrigStem) {
      docInlineInputEl.value = docInlineOrigStem;
      autoSizeInlineTitle();
      if (focusEditorAfter && typeof setCaret === "function") setCaret(0, 0);
      return;
    }
    if (nextStem === "." || nextStem === ".." || /[\\/:*?"<>|\x00-\x1f]/.test(nextStem)) {
      if (typeof showToast === "function") showToast("文件名不能包含 / \\ : * ? \" < > | 等特殊字符");
      docInlineInputEl.value = docInlineOrigStem;
      autoSizeInlineTitle();
      return;
    }
    if (state.readonly) {
      docInlineInputEl.value = docInlineOrigStem;
      autoSizeInlineTitle();
      return;
    }
    var oldPath = docInlineOrigPath;
    var myEpoch = docEpoch;
    if (oldPath) {
      var nextName = /\.(md|markdown|mdown|txt)$/i.test(nextStem)
        ? nextStem
        : (nextStem + (docInlineOrigExt || ".md"));
      docInlineBusy = true;
      api("/api/fs/rename", { path: oldPath, name: nextName }).then(function (r) {
        docInlineBusy = false;
        if (myEpoch !== docEpoch) return;
        if (!r || r.error) {
          if (typeof showToast === "function") showToast("重命名失败：" + ((r && r.error) || "未知错误"));
          docInlineInputEl.value = docInlineOrigStem;
          autoSizeInlineTitle();
          return;
        }
        applyFileRenameState(oldPath, r);
        refreshFolder(folderOf(oldPath));
        if (typeof showToast === "function") showToast("已重命名为「" + nextStem + "」");
        if (focusEditorAfter && typeof setCaret === "function") setCaret(0, 0);
      }).catch(function () {
        docInlineBusy = false;
        if (myEpoch !== docEpoch) return;
        if (typeof showToast === "function") showToast("重命名失败：请求异常");
        docInlineInputEl.value = docInlineOrigStem;
        autoSizeInlineTitle();
      });
    } else if (state.folder) {
      var sep = state.folder.indexOf("\\") >= 0 ? "\\" : "/";
      var base = state.folder.replace(/[\\/]+$/, "");
      var targetName = /\.(md|markdown|mdown|txt)$/i.test(nextStem) ? nextStem : (nextStem + ".md");
      var targetPath = base + sep + targetName;
      docInlineBusy = true;
      api("/api/save", { path: targetPath, noOverwrite: true }).then(function (r) {
        docInlineBusy = false;
        if (myEpoch !== docEpoch) return;
        if (!r || r.error) {
          if (typeof showToast === "function") showToast("保存失败：" + ((r && r.error) || "未知错误"));
          docInlineInputEl.value = docInlineOrigStem;
          autoSizeInlineTitle();
          return;
        }
        if (r.state) paintMeta(state.view, r.state);
        if (r.tabs && typeof renderTabs === "function") renderTabs(r.tabs);
        refreshFolder(state.folder);
        if (typeof showToast === "function") showToast("已保存为「" + nextStem + "」");
        if (focusEditorAfter && typeof setCaret === "function") setCaret(0, 0);
      }).catch(function () {
        docInlineBusy = false;
        if (myEpoch !== docEpoch) return;
        if (typeof showToast === "function") showToast("保存失败：请求异常");
        docInlineInputEl.value = docInlineOrigStem;
        autoSizeInlineTitle();
      });
    } else {
      docInlineInputEl.value = docInlineOrigStem;
      autoSizeInlineTitle();
      if (typeof showToast === "function") showToast("请先打开文件夹或保存笔记后再修改文件名");
    }
  }

  if (docInlineInputEl) {
    docInlineInputEl.addEventListener("compositionstart", function () { docInlineComposing = true; });
    docInlineInputEl.addEventListener("compositionend", function () {
      docInlineComposing = false;
      autoSizeInlineTitle();
    });
    docInlineInputEl.addEventListener("input", function () {
      if (/[\r\n]/.test(docInlineInputEl.value)) {
        var pos = docInlineInputEl.selectionStart || 0;
        var before = docInlineInputEl.value.slice(0, pos).replace(/[\r\n]+/g, "");
        docInlineInputEl.value = docInlineInputEl.value.replace(/[\r\n]+/g, "");
        try { docInlineInputEl.setSelectionRange(before.length, before.length); } catch (e) {}
      }
      autoSizeInlineTitle();
    });
    docInlineInputEl.addEventListener("keydown", function (ev) {
      if (docInlineComposing || ev.isComposing || ev.keyCode === 229) return;
      if (ev.key === "Enter") {
        ev.preventDefault();
        docInlineCancelled = false;
        commitInlineTitleRename(true);
        docInlineInputEl.blur();
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        docInlineCancelled = true;
        docInlineInputEl.value = docInlineOrigStem;
        autoSizeInlineTitle();
        docInlineInputEl.blur();
      } else if (ev.key === "ArrowDown" && docInlineInputEl.selectionStart === docInlineInputEl.value.length) {
        ev.preventDefault();
        docInlineInputEl.blur();
        if (typeof setCaret === "function") setCaret(0, 0);
      }
    });
    docInlineInputEl.addEventListener("blur", function () {
      if (docInlineCancelled) {
        docInlineCancelled = false;
        return;
      }
      commitInlineTitleRename(false);
    });
    window.addEventListener("resize", autoSizeInlineTitle);
  }

  function syncWelcomeHero() {
    if (!welcomeHeroEl) {
      syncDocInlineTitle();
      return;
    }
    var show = !welcomeHeroDismissed && isWelcomeDoc();
    welcomeHeroEl.classList.toggle("is-hidden", !show);
    syncDocInlineTitle();
    if (!show) return;
    var verEl = document.getElementById("welcome-ver");
    if (verEl && state.version) verEl.textContent = "v" + state.version;
    var recentEl = document.getElementById("welcome-recent");
    if (recentEl) {
      recentEl.replaceChildren();
      var list = (state.recent || []).filter(function (p) {
        return p && baseName(p) !== "欢迎使用点墨.md";
      }).slice(0, 4);
      recentEl.classList.toggle("is-hidden", !list.length);
      if (list.length) {
        recentEl.appendChild(el("span", "wh-recent-label", "最近打开"));
        list.forEach(function (p) {
          var chip = el("button", "wh-recent-chip", baseName(p));
          chip.type = "button";
          chip.title = p;
          chip.addEventListener("click", function () { openPath(p); });
          recentEl.appendChild(chip);
        });
      }
    }
  }

  if (welcomeHeroEl) {
    var whHide = document.getElementById("btn-welcome-hide");
    if (whHide) {
      whHide.addEventListener("click", function () {
        welcomeHeroDismissed = true;
        syncWelcomeHero();
      });
    }
    var whFolder = document.getElementById("wh-open-folder");
    if (whFolder) whFolder.addEventListener("click", openFolder);
    var whFile = document.getElementById("wh-open-file");
    if (whFile) whFile.addEventListener("click", openFile);
    var whNew = document.getElementById("wh-new-note");
    if (whNew) whNew.addEventListener("click", newTab);
    var whAppear = document.getElementById("wh-appearance");
    if (whAppear) {
      whAppear.addEventListener("click", function () {
        openSettings();
        openSetPage("appearance", "外观与字体");
      });
    }
  }

  function loadRecent() {
    api("/api/recent", {}).then(function (r) {
      state.recent = (r && r.recent) || [];
      syncWelcomeHero();
      renderTree();
    }).catch(function () {});
  }

  function renderTabs(data) {
    var box = document.getElementById("tabs");
    if (!box || !data) return;
    var list = data.tabs || [];
    box.replaceChildren();
    list.forEach(function (t) {
      var tab = el("button", "tab-item" + (t.active ? " is-on" : ""), t.title + (t.dirty ? " •" : ""));
      tab.setAttribute("type", "button");
      tab.title = t.path || "未保存";
      tab.addEventListener("click", function () { selectTab(t.index); });
      if (list.length > 1) {
        var close = el("span", "tab-close", "\u00d7");
        close.addEventListener("click", function (ev) {
          ev.stopPropagation();
          if (t.dirty) {
            showConfirmDialog({
              title: "关闭未保存标签",
              body: "「" + t.title + "」有未保存的修改，仍要关闭吗？",
              confirmLabel: "仍然关闭",
              danger: true
            }).then(function (ok) { if (ok) closeTab(t.index); });
            return;
          }
          closeTab(t.index);
        });
        tab.appendChild(close);
      }
      box.appendChild(tab);
    });
    var add = el("button", "tab-add", "+");
    add.setAttribute("type", "button");
    add.title = "新建标签";
    add.addEventListener("click", newTab);
    box.appendChild(add);
    box.className = "tabs" + (list.length > 1 ? " is-multi" : "");
  }

  // ----- crash-recovery drafts -----

  var draftBanner = document.getElementById("draft-banner");
  var draftTimer = 0;

  function hideDraftBanner() {
    if (draftBanner) draftBanner.className = "draft-banner is-hidden";
  }

  function scheduleDraft() {
    clearTimeout(draftTimer);
    draftTimer = setTimeout(function () {
      if (!state.meta || !state.meta.dirty) return;
      api("/api/draft", { text: readText() }).catch(function () {});
    }, 2000);
  }

  function showDraftBanner(text) {
    if (!draftBanner) return;
    draftBanner.className = "draft-banner";
    var restore = document.getElementById("draft-restore");
    var discard = document.getElementById("draft-discard");
    if (restore) {
      restore.onclick = function () {
        hideDraftBanner();
        submitText(text, { line: 0, col: 0 });
        api("/api/draft/discard", {}).catch(function () {});
      };
    }
    if (discard) {
      discard.onclick = function () {
        hideDraftBanner();
        api("/api/draft/discard", {}).catch(function () {});
      };
    }
  }

  // ----- external file change auto-follow & conflict guard -----

  var extChangeBanner = document.getElementById("ext-change-banner");
  var extChangeMsg = document.getElementById("ext-change-msg");
  var extChangeReloadBtn = document.getElementById("ext-change-reload");
  var extChangeKeepBtn = document.getElementById("ext-change-keep");
  var extWatchInFlight = false;
  var extDeletedAcknowledgedPath = "";

  function hideExtChangeBanner() {
    if (extChangeBanner) extChangeBanner.className = "draft-banner ext-change-banner is-hidden";
  }

  function showExtChangeBanner(mode, path) {
    if (!extChangeBanner) return;
    extChangeBanner.className = "draft-banner ext-change-banner";
    if (mode === "deleted") {
      if (extChangeMsg) extChangeMsg.textContent = "原文件已被外部删除或移动，按 Ctrl+S 可重新写回磁盘";
      if (extChangeReloadBtn) extChangeReloadBtn.classList.add("is-hidden");
      if (extChangeKeepBtn) extChangeKeepBtn.textContent = "知道了";
    } else {
      if (extChangeMsg) extChangeMsg.textContent = "磁盘文件已被外部修改，当前有未保存改动";
      if (extChangeReloadBtn) extChangeReloadBtn.classList.remove("is-hidden");
      if (extChangeKeepBtn) extChangeKeepBtn.textContent = "保留当前编辑";
    }
    if (extChangeReloadBtn) {
      extChangeReloadBtn.onclick = function () {
        var myEpoch = ++docEpoch;
        editSeq += 1;
        var savedTop = scroller ? scroller.scrollTop : 0;
        var prevCaret = typeof caretPos === "function" ? caretPos() : { line: 0, col: 0 };
        api("/api/fs/reload", { action: "reload" }).then(function (r) {
          if (myEpoch !== docEpoch) return;
          if (!r || r.error) {
            if (typeof showToast === "function") showToast("重新加载失败：" + ((r && r.error) || "未知错误"));
            return;
          }
          hideExtChangeBanner();
          extDeletedAcknowledgedPath = "";
          if (typeof r.text === "string") setDocLinesFromText(r.text);
          if (r.view) {
            paint(r.view);
            paintMeta(r.view, r.state);
          }
          if (r.tabs) renderTabs(r.tabs);
          var maxLine = Math.max(0, (r.view && r.view.lines ? r.view.lines.length : 1) - 1);
          setCaret(Math.min(prevCaret.line || 0, maxLine), prevCaret.col || 0);
          if (scroller) scroller.scrollTop = savedTop;
          if (typeof refreshBacklinks === "function") refreshBacklinks();
          if (typeof showToast === "function") showToast("已重新加载磁盘版本（旧版本已存入历史快照）");
        }).catch(function () {});
      };
    }
    if (extChangeKeepBtn) {
      extChangeKeepBtn.onclick = function () {
        hideExtChangeBanner();
        if (mode === "deleted") {
          extDeletedAcknowledgedPath = path || (state.meta && state.meta.path) || "";
          return;
        }
        api("/api/fs/reload", { action: "keep" }).catch(function () {});
      };
    }
  }

  function checkExternalFileChange() {
    if (embedMode || nativeBridge || extWatchInFlight) return;
    if (document.hidden || composing || inFlight || state.table) return;
    if (!state.meta || !state.meta.path || state.meta.path.indexOf("://") >= 0) return;
    extWatchInFlight = true;
    var watchEpoch = docEpoch;
    var watchSeq = editSeq;
    var savedTop = scroller ? scroller.scrollTop : 0;
    var prevCaret = typeof caretPos === "function" ? caretPos() : { line: 0, col: 0 };
    api("/api/fs/watch", { autoReload: true }).then(function (r) {
      extWatchInFlight = false;
      if (watchEpoch !== docEpoch || watchSeq !== editSeq || !r || !r.changed) {
        if (r && !r.changed && !r.deleted) {
          extDeletedAcknowledgedPath = "";
        }
        return;
      }
      if (r.deleted) {
        if (extDeletedAcknowledgedPath !== (r.path || "")) {
          showExtChangeBanner("deleted", r.path || "");
        }
        return;
      }
      extDeletedAcknowledgedPath = "";
      if (r.reloaded && r.view) {
        hideExtChangeBanner();
        if (typeof r.text === "string") setDocLinesFromText(r.text);
        paint(r.view);
        paintMeta(r.view, r.state);
        if (r.tabs) renderTabs(r.tabs);
        var maxLine = Math.max(0, (r.view.lines ? r.view.lines.length : 1) - 1);
        setCaret(Math.min(prevCaret.line || 0, maxLine), prevCaret.col || 0);
        if (scroller) scroller.scrollTop = savedTop;
        if (typeof refreshBacklinks === "function") refreshBacklinks();
        if (typeof showToast === "function") showToast("已自动同步外部修改");
      } else if (r.conflict) {
        showExtChangeBanner("conflict", r.path || "");
      }
    }).catch(function () {
      extWatchInFlight = false;
    });
  }

  if (!embedMode && !nativeBridge && window.location.search.indexOf("e2e") < 0) {
    window.addEventListener("focus", checkExternalFileChange);
    document.addEventListener("visibilitychange", function () {
      if (!document.hidden) checkExternalFileChange();
    });
    setInterval(function () {
      if (!document.hidden) checkExternalFileChange();
    }, 2500);
  }

  // ----- line menu: touch long-press and right click -----

  var lineMenuEl = document.getElementById("line-menu");

  function copyTextToClipboard(text) {
    try {
      var ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      ta.remove();
    } catch (e) {}
  }

  var imgModalEl = document.getElementById("img-modal");
  var imgModalTitleEl = document.getElementById("img-modal-title");
  var imgModalPicEl = document.getElementById("img-modal-pic");
  var imgModalErrEl = document.getElementById("img-modal-err");
  var imgModalRefsEl = document.getElementById("img-modal-refs");
  var imgModalMetaEl = document.getElementById("img-modal-meta");
  var imgModalCloseBtn = document.getElementById("img-modal-close");
  var imgModalCopyBtn = document.getElementById("img-modal-copy");
  var imgModalInsertBtn = document.getElementById("img-modal-insert");
  var currentPreviewImagePath = "";
  var imgRefReqId = 0;

  function relativeAssetPath(filePath) {
    var p = String(filePath || "");
    if (state.folder) {
      var rootNorm = state.folder.replace(/\\/g, "/").replace(/\/+$/, "");
      var pNorm = p.replace(/\\/g, "/");
      if (pNorm.toLowerCase().indexOf(rootNorm.toLowerCase() + "/") === 0) {
        return pNorm.slice(rootNorm.length + 1);
      }
    }
    return baseName(p);
  }

  function relativeRefFolder(notePath) {
    var dir = parentOf(notePath);
    if (!dir) return "";
    if (state.folder) {
      var rootNorm = state.folder.replace(/\\/g, "/").replace(/\/+$/, "");
      var dNorm = dir.replace(/\\/g, "/");
      if (dNorm.toLowerCase() === rootNorm.toLowerCase()) return "";
      if (dNorm.toLowerCase().indexOf(rootNorm.toLowerCase() + "/") === 0) {
        return dNorm.slice(rootNorm.length + 1);
      }
    }
    return baseName(dir);
  }

  function loadImageReferences(filePath) {
    if (!imgModalRefsEl) return;
    var reqId = ++imgRefReqId;
    imgModalRefsEl.replaceChildren();
    var head = el("div", "img-refs-head", "引用位置 · 查找中…");
    imgModalRefsEl.appendChild(head);
    api("/api/assets/refs", { path: filePath, root: state.folder || "" }).then(function (r) {
      if (reqId !== imgRefReqId || !imgModalEl || imgModalEl.classList.contains("is-hidden")) return;
      imgModalRefsEl.replaceChildren();
      var refs = (r && Array.isArray(r.refs)) ? r.refs : [];
      imgModalRefsEl.appendChild(el("div", "img-refs-head", "引用此图片的笔记（" + refs.length + " 处，点击跳转）"));
      if (!refs.length) {
        imgModalRefsEl.appendChild(el("div", "img-refs-empty", "当前工作区暂无笔记引用此图片"));
        return;
      }
      var list = el("div", "img-refs-list");
      refs.forEach(function (ref) {
        var row = document.createElement("button");
        row.type = "button";
        row.className = "img-ref-row";
        row.title = ref.path;
        var top = el("div", "img-ref-top");
        top.appendChild(el("span", "img-ref-name", ref.name || baseName(ref.path)));
        var relDir = relativeRefFolder(ref.path);
        if (relDir) top.appendChild(el("span", "img-ref-dir", relDir));
        top.appendChild(el("span", "img-ref-line", "第 " + ((ref.line || 0) + 1) + " 行"));
        row.appendChild(top);
        if (ref.preview) row.appendChild(el("div", "img-ref-preview", ref.preview));
        row.addEventListener("click", function () {
          closeImagePreview();
          openPathAt(ref.path, ref.line || 0, 0);
        });
        list.appendChild(row);
      });
      imgModalRefsEl.appendChild(list);
    }).catch(function () {
      if (reqId !== imgRefReqId || !imgModalRefsEl) return;
      imgModalRefsEl.replaceChildren();
      imgModalRefsEl.appendChild(el("div", "img-refs-empty", "查找引用笔记失败"));
    });
  }

  function jumpToImageRef(filePath) {
    if (!filePath) return;
    api("/api/assets/refs", { path: filePath, root: state.folder || "" }).then(function (r) {
      var refs = (r && Array.isArray(r.refs)) ? r.refs : [];
      if (!refs.length) {
        if (typeof showToast === "function") showToast("当前工作区暂无笔记引用此图片");
        return;
      }
      if (refs.length === 1) {
        var target = refs[0];
        openPathAt(target.path, target.line || 0, 0);
        if (typeof showToast === "function") {
          showToast("已跳转到 " + (target.name || baseName(target.path)) + " 第 " + ((target.line || 0) + 1) + " 行");
        }
        return;
      }
      openImagePreview(filePath);
    }).catch(function () {
      if (typeof showToast === "function") showToast("查找引用笔记失败");
    });
  }

  function openNoteImagePreview(rawSrc) {
    if (!rawSrc) return;
    api("/api/assets/locate", { src: rawSrc, root: state.folder || "" }).then(function (r) {
      var located = (r && r.path) ? r.path : "";
      openImagePreview(located || rawSrc, rawSrc);
    }).catch(function () {
      openImagePreview(rawSrc, rawSrc);
    });
  }

  function insertImageRef(filePath) {
    if (!filePath) return;
    if (state.readonly) {
      if (typeof showToast === "function") showToast("当前为只读模式，无法插入");
      return;
    }
    var refText = "![[" + baseName(filePath) + "]]";
    var text = readText();
    var off = selectionRange() || { start: text.length, end: text.length };
    var next = text.slice(0, off.start) + refText + text.slice(off.end);
    submitText(next, offsetToPos(next, off.start + refText.length));
    if (typeof showToast === "function") showToast("已插入图片引用");
  }

  var imgModalPrevFocus = null;

  function closeImagePreview() {
    if (!imgModalEl || imgModalEl.classList.contains("is-hidden")) return;
    imgRefReqId += 1;
    imgModalEl.className = "img-modal is-hidden";
    currentPreviewImagePath = "";
    if (imgModalRefsEl) imgModalRefsEl.replaceChildren();
    syncModalBodyLock();
    if (imgModalPrevFocus && imgModalPrevFocus.focus) {
      try { imgModalPrevFocus.focus({ preventScroll: true }); } catch (e) {}
    } else {
      write.focus({ preventScroll: true });
    }
    imgModalPrevFocus = null;
  }

  function openImagePreview(filePath, displaySrc) {
    if (!imgModalEl || !imgModalPicEl) return;
    imgModalPrevFocus = document.activeElement;
    currentPreviewImagePath = filePath;
    var leaf = baseName(filePath);
    if (imgModalTitleEl) imgModalTitleEl.textContent = leaf;
    if (imgModalErrEl) imgModalErrEl.classList.add("is-hidden");
    imgModalPicEl.classList.remove("is-hidden");
    if (imgModalMetaEl) imgModalMetaEl.textContent = "加载中…";

    imgModalPicEl.onload = function () {
      if (imgModalMetaEl) {
        imgModalMetaEl.textContent = imgModalPicEl.naturalWidth + " × " + imgModalPicEl.naturalHeight + " px · " + leaf;
      }
    };
    imgModalPicEl.onerror = function () {
      imgModalPicEl.classList.add("is-hidden");
      if (imgModalErrEl) imgModalErrEl.classList.remove("is-hidden");
      if (imgModalMetaEl) imgModalMetaEl.textContent = "无法预览该图片";
    };
    imgModalPicEl.alt = leaf;
    var srcRaw = displaySrc || filePath || "";
    var isExternal = /^(https?:|data:|blob:)/i.test(srcRaw);
    var assetArg = isExternal ? srcRaw : (String(filePath || "").indexOf("content://") === 0 ? filePath : relativeAssetPath(filePath));
    imgModalPicEl.src = isExternal ? srcRaw : ("/api/asset?path=" + encodeURIComponent(assetArg));
    imgModalEl.className = "img-modal";
    syncModalBodyLock();
    if (imgModalCloseBtn) imgModalCloseBtn.focus({ preventScroll: true });
    if (isExternal) {
      if (imgModalRefsEl) {
        imgModalRefsEl.replaceChildren();
        imgModalRefsEl.appendChild(el("div", "img-refs-empty", "外部链接图片不追踪本地笔记引用"));
      }
    } else {
      loadImageReferences(filePath);
    }
  }

  if (imgModalEl) {
    imgModalEl.addEventListener("click", function (ev) {
      if (ev.target === imgModalEl) closeImagePreview();
    });
    if (imgModalCloseBtn) imgModalCloseBtn.addEventListener("click", closeImagePreview);
    if (imgModalCopyBtn) {
      imgModalCopyBtn.addEventListener("click", function () {
        if (!currentPreviewImagePath) return;
        copyTextToClipboard("![[" + baseName(currentPreviewImagePath) + "]]");
        if (typeof showToast === "function") showToast("已复制图片引用");
      });
    }
    if (imgModalInsertBtn) {
      imgModalInsertBtn.addEventListener("click", function () {
        var target = currentPreviewImagePath;
        closeImagePreview();
        insertImageRef(target);
      });
    }
    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape" && !imgModalEl.classList.contains("is-hidden")) {
        if (dialogEl && dialogEl.className.indexOf("is-hidden") < 0) return;
        ev.preventDefault();
        ev.stopImmediatePropagation();
        closeImagePreview();
      }
    }, true);
  }

  function hideLineMenu() {
    if (lineMenuEl) {
      lineMenuEl.className = "ctx-menu is-hidden";
      lineMenuEl.setAttribute("aria-hidden", "true");
    }
  }

  function showLineMenu(x, y, lineNo) {
    if (!lineMenuEl || isNaN(lineNo)) return;
    lineMenuEl.replaceChildren();
    var actions = [
      ["复制此行", function () { copyTextToClipboard(readText().split("\n")[lineNo] || ""); }]
    ];
    if (!state.readonly) {
      actions.push(
        ["删除此行", function () { setCaret(domIndexOf(lineNo), 0); deleteLines(); }],
        ["上移", function () { setCaret(domIndexOf(lineNo), 0); moveLines(-1); }],
        ["下移", function () { setCaret(domIndexOf(lineNo), 0); moveLines(1); }]
      );
    }
    actions.forEach(function (action) {
      var btn = el("button", "ctx-item", action[0]);
      btn.setAttribute("type", "button");
      btn.addEventListener("click", function () {
        hideLineMenu();
        action[1]();
      });
      lineMenuEl.appendChild(btn);
    });
    positionFloatingMenu(lineMenuEl, x, y);
  }

  var pressTimer = 0;
  var pressLine = -1;
  var pressX = 0;
  var pressY = 0;

  write.addEventListener("touchstart", function (ev) {
    if (ev.touches.length !== 1) return;
    var row = ev.target.closest && ev.target.closest(".md-line");
    if (!row) return;
    pressLine = parseInt(row.getAttribute("data-n"), 10);
    pressX = ev.touches[0].clientX;
    pressY = ev.touches[0].clientY;
    clearTimeout(pressTimer);
    pressTimer = setTimeout(function () {
      if (pressLine >= 0) showLineMenu(pressX, pressY, pressLine);
    }, 500);
  }, { passive: true });

  ["touchmove", "touchend", "touchcancel"].forEach(function (name) {
    write.addEventListener(name, function () { clearTimeout(pressTimer); }, { passive: true });
  });

  document.addEventListener("click", function (ev) {
    if (lineMenuEl && !lineMenuEl.contains(ev.target)) hideLineMenu();
  });
  document.addEventListener("touchstart", function (ev) {
    if (lineMenuEl && !lineMenuEl.contains(ev.target)) hideLineMenu();
  }, { passive: true });

  // ----- about / update -----

  var versionEl = document.getElementById("about-version");
  var valAboutVerEl = document.getElementById("val-about-ver");
  var checkUpdateBtn = document.getElementById("btn-check-update");
  var updateStatusValEl = document.getElementById("update-status-val");
  var autoUpdateBox = document.getElementById("opt-auto-update");
  var autoUpdateEnabled = true;

  function applyVersionText(ver) {
    var display = ver ? ("v" + String(ver).replace(/^v/i, "")) : "未知";
    if (versionEl) versionEl.textContent = display;
    if (valAboutVerEl) valAboutVerEl.textContent = display;
  }

  function showVersion() {
    if (state.version) {
      applyVersionText(state.version);
      return;
    }
    if (versionEl) versionEl.textContent = "…";
    if (valAboutVerEl) valAboutVerEl.textContent = "…";
    fetch("/api/boot").then(function (r) { return r.json(); }).then(function (b) {
      if (b && b.version) state.version = b.version;
      applyVersionText(state.version);
    }).catch(function () {
      applyVersionText("");
    });
  }

  function applyAutoUpdate(on) {
    autoUpdateEnabled = !!on;
    if (autoUpdateBox) autoUpdateBox.checked = autoUpdateEnabled;
    try { localStorage.setItem("mdrs.autoUpdate", autoUpdateEnabled ? "1" : "0"); } catch (e) {}
    if (nativeBridge && nativeBridge.setAutoUpdate) {
      try { nativeBridge.setAutoUpdate(autoUpdateEnabled); } catch (e) {}
    }
  }

  (function initAutoUpdate() {
    var on = true;
    if (nativeBridge && nativeBridge.getAutoUpdate) {
      try { on = !!nativeBridge.getAutoUpdate(); } catch (e) {}
    } else {
      try { on = localStorage.getItem("mdrs.autoUpdate") !== "0"; } catch (e) {}
    }
    applyAutoUpdate(on);
  })();

  if (autoUpdateBox) {
    autoUpdateBox.addEventListener("change", function () {
      applyAutoUpdate(autoUpdateBox.checked);
      showToast(autoUpdateEnabled ? "已开启自动检查更新提醒" : "已关闭自动检查更新提醒");
    });
  }

  // ----- a small modal used for the update flow -----

  var dialogEl = document.getElementById("dialog");

  function resetDialogProgress() {
    var bar = document.getElementById("dialog-progress");
    if (!bar) return;
    bar.classList.add("is-hidden");
    var fill = bar.firstElementChild;
    if (fill) fill.style.width = "0%";
  }

  var activeDialogCancel = null;
  var dialogPrevFocus = null;

  function hideDialog() {
    resetDialogProgress();
    if (dialogEl) dialogEl.className = "dialog is-hidden";
    syncModalBodyLock();
    if (activeDialogCancel) {
      var cancelFn = activeDialogCancel;
      activeDialogCancel = null;
      cancelFn();
    }
    var restore = dialogPrevFocus;
    dialogPrevFocus = null;
    if (restore && restore.focus && document.contains(restore)) {
      try { restore.focus({ preventScroll: true }); } catch (e) {}
    } else if (!activeTopModal()) {
      write.focus({ preventScroll: true });
    }
  }

  window.hideDialog = hideDialog;

  function showDialog(opts) {
    if (!dialogEl) return;
    if (activeDialogCancel) {
      var prevCancel = activeDialogCancel;
      activeDialogCancel = null;
      prevCancel();
    }
    dialogPrevFocus = document.activeElement;
    resetDialogProgress();
    var titleEl = document.getElementById("dialog-title");
    var bodyEl = document.getElementById("dialog-body");
    var actEl = document.getElementById("dialog-actions");
    if (titleEl) titleEl.textContent = opts.title || "";
    if (bodyEl) {
      bodyEl.replaceChildren();
      if (opts.body) bodyEl.appendChild(el("div", "dialog-text", opts.body));
    }
    var firstBtn = null;
    if (actEl) {
      actEl.replaceChildren();
      (opts.actions || []).forEach(function (a) {
        var btn = el("button", "dialog-btn" + (a.primary ? " is-primary" : "") + (a.danger ? " is-danger" : ""), a.label);
        btn.setAttribute("type", "button");
        if (a.id) btn.id = a.id;
        btn.addEventListener("click", function () {
          if (!a.keepOpen) hideDialog();
          if (a.onClick) a.onClick();
        });
        if (!firstBtn || a.primary) firstBtn = btn;
        actEl.appendChild(btn);
      });
    }
    dialogEl.className = "dialog";
    syncModalBodyLock();
    if (firstBtn) setTimeout(function () { firstBtn.focus({ preventScroll: true }); }, 15);
  }

  function showConfirmDialog(opts) {
    opts = opts || {};
    if (!dialogEl) {
      return Promise.resolve(window.confirm(opts.body || opts.title || "确认操作？"));
    }
    return new Promise(function (resolve) {
      var settled = false;
      var finish = function (val) {
        if (settled) return;
        settled = true;
        activeDialogCancel = null;
        if (dialogEl) dialogEl.className = "dialog is-hidden";
        syncModalBodyLock();
        var restore = dialogPrevFocus;
        dialogPrevFocus = null;
        if (restore && restore.focus && document.contains(restore)) {
          try { restore.focus({ preventScroll: true }); } catch (e) {}
        }
        resolve(!!val);
      };
      showDialog({
        title: opts.title || "确认",
        body: opts.body || "",
        actions: [
          { label: opts.cancelLabel || "取消", keepOpen: true, onClick: function () { finish(false); } },
          { label: opts.confirmLabel || "确定", primary: true, danger: !!opts.danger, keepOpen: true, onClick: function () { finish(true); } }
        ]
      });
      activeDialogCancel = function () { finish(false); };
    });
  }

  function showInputDialog(opts) {
    opts = opts || {};
    if (!dialogEl) {
      var fallback = window.prompt(opts.title || "输入", opts.value || "");
      return Promise.resolve(fallback ? fallback.trim() : "");
    }
    return new Promise(function (resolve) {
      var settled = false;
      var finish = function (val) {
        if (settled) return;
        settled = true;
        activeDialogCancel = null;
        if (dialogEl) dialogEl.className = "dialog is-hidden";
        syncModalBodyLock();
        var restore = dialogPrevFocus;
        dialogPrevFocus = null;
        if (restore && restore.focus && document.contains(restore)) {
          try { restore.focus({ preventScroll: true }); } catch (e) {}
        }
        resolve(val || "");
      };
      if (activeDialogCancel) {
        var prevCancel = activeDialogCancel;
        activeDialogCancel = null;
        prevCancel();
      }
      dialogPrevFocus = document.activeElement;
      resetDialogProgress();
      activeDialogCancel = function () { finish(""); };

      var titleEl = document.getElementById("dialog-title");
      var bodyEl = document.getElementById("dialog-body");
      var actEl = document.getElementById("dialog-actions");
      if (titleEl) titleEl.textContent = opts.title || "输入";

      var inp = document.createElement("input");
      inp.type = "text";
      inp.className = "dialog-input";
      inp.value = opts.value || "";
      if (opts.placeholder) inp.placeholder = opts.placeholder;
      inp.autocomplete = "off";
      inp.spellcheck = false;

      if (bodyEl) {
        bodyEl.replaceChildren();
        if (opts.label) {
          bodyEl.appendChild(el("label", "dialog-input-label", opts.label));
        }
        bodyEl.appendChild(inp);
      }

      var submit = function () {
        var v = inp.value.trim();
        if (!v) {
          inp.focus();
          return;
        }
        finish(v);
      };

      inp.addEventListener("keydown", function (ev) {
        if (ev.key === "Enter") {
          ev.preventDefault();
          ev.stopPropagation();
          submit();
        } else if (ev.key === "Escape") {
          ev.preventDefault();
          ev.stopPropagation();
          finish("");
        }
      });

      if (actEl) {
        actEl.replaceChildren();
        var cancelBtn = el("button", "dialog-btn", opts.cancelLabel || "取消");
        cancelBtn.type = "button";
        cancelBtn.addEventListener("click", function () { finish(""); });
        var okBtn = el("button", "dialog-btn is-primary", opts.confirmLabel || "确定");
        okBtn.type = "button";
        okBtn.addEventListener("click", submit);
        actEl.appendChild(cancelBtn);
        actEl.appendChild(okBtn);
      }

      dialogEl.className = "dialog";
      syncModalBodyLock();
      setTimeout(function () {
        inp.focus();
        var dot = inp.value.lastIndexOf(".");
        if (dot > 0) inp.setSelectionRange(0, dot);
        else inp.select();
      }, 15);
    });
  }

  function pickNativeDialog(endpoint, payload, fallbackOpts) {
    if (!nativeBridge && !embedMode) {
      return api(endpoint, payload || {}, { timeout: 0 }).then(function (r) {
        if (r && r.path) return r.path;
        if (r && r.cancelled) return "";
        return showInputDialog(fallbackOpts);
      });
    }
    return showInputDialog(fallbackOpts);
  }

  var toastEl = document.getElementById("toast");
  var toastTimer = 0;

  function showToast(msg) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.className = "toast";
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () {
      toastEl.className = "toast is-hidden";
    }, 2200);
  }

  if (dialogEl) {
    dialogEl.addEventListener("click", function (ev) {
      if (ev.target === dialogEl) hideDialog();
    });
    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape" && !dialogEl.classList.contains("is-hidden")) {
        ev.preventDefault();
        ev.stopImmediatePropagation();
        hideDialog();
      }
    }, true);
  }

  function formatSpeed(bps) {
    if (!bps || bps <= 0) return "";
    if (bps >= 1048576) return (bps / 1048576).toFixed(1) + " MB/s";
    if (bps >= 1024) return Math.round(bps / 1024) + " KB/s";
    return Math.round(bps) + " B/s";
  }

  function showDownloadProgressDialog(version, initialText) {
    showDialog({
      title: "正在下载 " + (version || "新版本"),
      body: initialText || "正在测速选择最快线路…",
      actions: [
        {
          label: "后台下载",
          primary: true,
          onClick: function () { showToast("已转入后台下载，可在通知栏查看进度"); }
        },
        {
          label: "取消下载",
          onClick: function () {
            if (nativeBridge && nativeBridge.cancelUpdateDownload) {
              nativeBridge.cancelUpdateDownload();
            }
          }
        }
      ]
    });
    setDialogProgress(0);
  }

  function startUpdateDownload(r, preferMirror) {
    var mirrorsList = (embedMode ? r.apkMirrors : r.exeMirrors) || [];
    mirrorsList = mirrorsList.filter(function (m) { return !!m; });
    var url = embedMode ? r.apk : r.exe;
    if (!embedMode && preferMirror && mirrorsList.length) {
      url = mirrorsList[0];
    }
    if (!url) url = r.url || "https://github.com/YouRanxi/dianmo/releases";
    if (embedMode && nativeBridge) {
      // Order matters on a network that cannot reach github.com: a blocked
      // direct URL stalls until the connect timeout. When the release publishes
      // a SHA-256 the mirror copies are just as trustworthy, so try them first
      // and keep the canonical URL as the last resort.
      var mirrors = mirrorsList;
      var verified = !!(r.apkSha256 && String(r.apkSha256).length);
      var list = [];
      if (verified) {
        list = mirrors.slice();
        if (r.apk) list.push(r.apk);
      } else {
        if (r.apk) list.push(r.apk);
        list = list.concat(mirrors);
      }
      if (!list.length && url) list.push(url);
      showDownloadProgressDialog(r.latest || "新版本", "正在测速选择最快线路…");
      var name = "dianmo-" + (r.latest || "latest") + ".apk";
      if (nativeBridge.installUpdateUrls) {
        // several mirrors + a checksum: a truncated download is retried instead
        // of surfacing later as an "invalid signature" at install time
        nativeBridge.installUpdateUrls(JSON.stringify(list), name, r.apkSha256 || "");
      } else if (nativeBridge.installUpdate) {
        nativeBridge.installUpdate(list[0] || url, name);
      }
      return;
    }
    // desktop: hand the installer to the browser
    window.open(url, "_blank", "noreferrer");
  }

  function renderUpdate(r) {
    if (!r || r.error) {
      showToast((r && r.error) || "检查失败：无法连接更新服务");
      return;
    }
    if (r.hasUpdate) {
      var actions;
      if (!embedMode && r.exeMirrors && r.exeMirrors.length) {
        actions = [
          { label: "国内高速下载", primary: true, onClick: function () { startUpdateDownload(r, true); } },
          { label: "GitHub 直连", onClick: function () { startUpdateDownload(r, false); } },
          { label: "稍后" }
        ];
      } else {
        actions = [
          { label: "下载并安装", primary: true, onClick: function () { startUpdateDownload(r, true); } },
          { label: "稍后" }
        ];
      }
      showDialog({
        title: "发现新版本 " + r.latest,
        body: (r.notes ? r.notes + "\n\n" : "") + "当前版本 " + (r.current || state.version),
        actions: actions
      });
      return;
    }
    // already current: a short line is enough, no modal
    showToast("已是最新（" + (r.latest || state.version) + "）");
  }

  window.__mdrsUpdateProgress = function (done, total, speedBps, route) {
    var text = document.querySelector("#dialog-body .dialog-text");
    if (!text) return;
    var routePart = route ? (route + " · ") : "";
    var spd = formatSpeed(speedBps);
    var spdPart = spd ? (" · " + spd) : "";
    if (total > 0) {
      var pct = Math.min(100, Math.round((done / total) * 100));
      text.textContent = routePart + pct + "% · " + (done / 1048576).toFixed(1) + " / " + (total / 1048576).toFixed(1) + " MB" + spdPart;
      setDialogProgress(done / total);
    } else if (done > 0) {
      text.textContent = routePart + "已下载 " + (done / 1048576).toFixed(1) + " MB" + spdPart;
    } else if (route) {
      text.textContent = route + "…";
    }
  };

  function setDialogProgress(ratio) {
    var bar = document.getElementById("dialog-progress");
    if (!bar) return;
    bar.classList.remove("is-hidden");
    var fill = bar.firstElementChild;
    if (fill) fill.style.width = Math.max(0, Math.min(1, ratio)) * 100 + "%";
  }

  window.__mdrsToast = showToast;
  window.__mdrsUpdateCancelled = function () {
    hideDialog();
    showToast("已取消更新下载");
  };
  window.__mdrsUpdateFailed = function (msg) {
    showDialog({ title: "下载失败", body: msg || "网络不可用", actions: [{ label: "好", primary: true }] });
  };

  function checkUpdate() {
    if (nativeBridge && nativeBridge.updateDownloadState) {
      try {
        var st = JSON.parse(nativeBridge.updateDownloadState() || "{}");
        if (st && st.running) {
          showDownloadProgressDialog(st.version || "新版本", "正在后台下载…");
          window.__mdrsUpdateProgress(st.done || 0, st.total || -1, st.speedBps || 0, st.route || "");
          return;
        }
      } catch (e) {}
    }
    if (!checkUpdateBtn || checkUpdateBtn.disabled) return;
    checkUpdateBtn.disabled = true;
    if (updateStatusValEl) updateStatusValEl.textContent = "检查中…";
    var restore = function () {
      checkUpdateBtn.disabled = false;
      if (updateStatusValEl) updateStatusValEl.textContent = "点击检查";
    };
    // Android has no curl: the shell does the request and calls back
    if (nativeBridge && nativeBridge.checkUpdate) {
      nativeBridge.checkUpdate();
      setTimeout(restore, 1200);
      return;
    }
    api("/api/update", {}, { timeout: 25000 }).then(function (r) {
      restore();
      renderUpdate(r);
    }).catch(function () {
      restore();
      showToast("检查失败：无法连接更新服务（检查网络或代理）");
    });
  }

  window.__mdrsUpdateResult = function (json) {
    if (checkUpdateBtn) checkUpdateBtn.disabled = false;
    if (updateStatusValEl) updateStatusValEl.textContent = "点击检查";
    try {
      renderUpdate(typeof json === "string" ? JSON.parse(json) : json);
    } catch (e) {
      showToast("检查失败：返回内容无法解析");
    }
  };

  var exportSheetBtn = document.getElementById("btn-export-sheet");
  if (exportSheetBtn) {
    exportSheetBtn.addEventListener("click", function () {
      if (exportSheetBtn.disabled) return;
      if (embedMode && nativeBridge && nativeBridge.exportText) {
        exportSheetBtn.disabled = true;
        var name = defaultExportStem() + ".html";
        api("/api/export", { inline: true, allowRawHtml: false }).then(function (r) {
          exportSheetBtn.disabled = false;
          if (!r || r.error) { showToast((r && r.error) || "导出失败"); return; }
          nativeBridge.exportText(r.html || "", name);
          closeSettings(true);
        }).catch(function () {
          exportSheetBtn.disabled = false;
          showToast("导出失败");
        });
        return;
      }
      closeSettings(true);
      exportHtml();
    });
  }

  // ----- Better Export PDF modal (direct vector PDF, no printer dialog) -----

  var pdfModalEl = document.getElementById("pdf-modal");
  var pdfCardEl = document.getElementById("pdf-card");
  var pdfCloseEl = document.getElementById("pdf-close");
  var pdfTabOptsEl = document.getElementById("pdf-tab-opts");
  var pdfTabPreviewEl = document.getElementById("pdf-tab-preview");
  var pdfSizeSelEl = document.getElementById("pdf-size-sel");
  var pdfMarginRangeEl = document.getElementById("pdf-margin-range");
  var pdfMarginValEl = document.getElementById("pdf-margin-val");
  var pdfMarginCustomBtnEl = document.getElementById("pdf-margin-custom-btn");
  var pdfMarginSidesEl = document.getElementById("pdf-margin-sides");
  var pdfMtEl = document.getElementById("pdf-mt");
  var pdfMbEl = document.getElementById("pdf-mb");
  var pdfMlEl = document.getElementById("pdf-ml");
  var pdfMrEl = document.getElementById("pdf-mr");
  var pdfScaleRangeEl = document.getElementById("pdf-scale-range");
  var pdfScaleValEl = document.getElementById("pdf-scale-val");
  var pdfPreviewFrame = document.getElementById("pdf-preview-frame");
  var pdfSheetFrame = document.getElementById("pdf-sheet-frame");
  var pdfPreviewMeta = document.getElementById("pdf-preview-meta");
  var pdfOutPathEl = document.getElementById("pdf-out-path");
  var pdfPathLabelEl = document.getElementById("pdf-path-label");
  var pdfStatusEl = document.getElementById("pdf-status");
  var pdfDoBtn = document.getElementById("btn-pdf-do");
  var pdfShowTitleEl = document.getElementById("pdf-show-title");
  var pdfIncludeTocEl = document.getElementById("pdf-include-toc");
  var pdfHeaderFooterEl = document.getElementById("pdf-header-footer");
  var pdfRawHtmlEl = document.getElementById("pdf-raw-html");
  var pdfPreviewTimer = 0;

  var pdfOpts = {
    pageSize: "A4",
    landscape: false,
    marginMm: 22,
    marginTop: 22,
    marginRight: 22,
    marginBottom: 22,
    marginLeft: 22,
    customMargins: false,
    scale: 1,
    showTitle: true,
    includeToc: false,
    headerFooter: true,
    allowRawHtml: false
  };

  function clampMarginMm(v, fallback) {
    var n = Number(v);
    if (!isFinite(n)) return fallback;
    return Math.max(0, Math.min(45, Math.round(n)));
  }

  function applyUniformMargin(mm) {
    var m = clampMarginMm(mm, 22);
    pdfOpts.marginMm = m;
    pdfOpts.marginTop = m;
    pdfOpts.marginRight = m;
    pdfOpts.marginBottom = m;
    pdfOpts.marginLeft = m;
    pdfOpts.customMargins = false;
  }

  try {
    var savedPdf = JSON.parse(localStorage.getItem("mdrs.pdfOpts") || "null");
    if (savedPdf && typeof savedPdf === "object") {
      if (savedPdf.pageSize) pdfOpts.pageSize = String(savedPdf.pageSize);
      if (typeof savedPdf.landscape === "boolean") pdfOpts.landscape = savedPdf.landscape;
      var hasSideFields = typeof savedPdf.marginTop === "number"
        && typeof savedPdf.marginRight === "number"
        && typeof savedPdf.marginBottom === "number"
        && typeof savedPdf.marginLeft === "number";
      if (!hasSideFields && savedPdf.marginMm === 18) {
        applyUniformMargin(22);
      } else {
        if (typeof savedPdf.marginMm === "number") pdfOpts.marginMm = clampMarginMm(savedPdf.marginMm, 22);
        pdfOpts.marginTop = clampMarginMm(hasSideFields ? savedPdf.marginTop : pdfOpts.marginMm, pdfOpts.marginMm);
        pdfOpts.marginRight = clampMarginMm(hasSideFields ? savedPdf.marginRight : pdfOpts.marginMm, pdfOpts.marginMm);
        pdfOpts.marginBottom = clampMarginMm(hasSideFields ? savedPdf.marginBottom : pdfOpts.marginMm, pdfOpts.marginMm);
        pdfOpts.marginLeft = clampMarginMm(hasSideFields ? savedPdf.marginLeft : pdfOpts.marginMm, pdfOpts.marginMm);
        pdfOpts.customMargins = typeof savedPdf.customMargins === "boolean"
          ? savedPdf.customMargins
          : !(pdfOpts.marginTop === pdfOpts.marginRight
            && pdfOpts.marginRight === pdfOpts.marginBottom
            && pdfOpts.marginBottom === pdfOpts.marginLeft);
      }
      if (typeof savedPdf.scale === "number" && isFinite(savedPdf.scale)) {
        pdfOpts.scale = Math.max(0.65, Math.min(1.4, savedPdf.scale));
      }
      if (typeof savedPdf.showTitle === "boolean") pdfOpts.showTitle = savedPdf.showTitle;
      if (typeof savedPdf.includeToc === "boolean") pdfOpts.includeToc = savedPdf.includeToc;
      if (typeof savedPdf.headerFooter === "boolean") pdfOpts.headerFooter = savedPdf.headerFooter;
      if (typeof savedPdf.allowRawHtml === "boolean") pdfOpts.allowRawHtml = savedPdf.allowRawHtml;
    }
  } catch (e) {}

  function savePdfOpts() {
    try { localStorage.setItem("mdrs.pdfOpts", JSON.stringify(pdfOpts)); } catch (e) {}
  }

  function todayIso() {
    var d = new Date();
    var pad = function (n) { return (n < 10 ? "0" : "") + n; };
    return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate());
  }

  function defaultExportStem() {
    var raw = (state.meta && state.meta.path) ? baseName(state.meta.path) : ((state.view && state.view.title) || "export");
    return String(raw).replace(/\.(md|markdown|mdown|txt)$/i, "").trim() || "export";
  }

  function defaultPdfStem() {
    return defaultExportStem();
  }

  function defaultPdfName() {
    return defaultPdfStem() + ".pdf";
  }

  function pdfAllSidesEqual() {
    return pdfOpts.marginTop === pdfOpts.marginRight
      && pdfOpts.marginRight === pdfOpts.marginBottom
      && pdfOpts.marginBottom === pdfOpts.marginLeft;
  }

  function setPdfTab(mode) {
    var isPreview = mode === "preview";
    if (pdfCardEl) pdfCardEl.classList.toggle("is-preview-tab", isPreview);
    if (pdfTabOptsEl) pdfTabOptsEl.classList.toggle("is-on", !isPreview);
    if (pdfTabPreviewEl) pdfTabPreviewEl.classList.toggle("is-on", isPreview);
    if (isPreview) refreshPdfPreview(false);
  }

  function syncPdfModalUi() {
    var toggleGroup = function (sel, attr, matchFn) {
      var btns = document.querySelectorAll(sel);
      for (var i = 0; i < btns.length; i++) {
        btns[i].classList.toggle("is-on", !!matchFn(btns[i].getAttribute(attr)));
      }
    };
    if (pdfSizeSelEl) pdfSizeSelEl.value = pdfOpts.pageSize;
    toggleGroup("#pdf-orient [data-land]", "data-land", function (v) { return (v === "1") === !!pdfOpts.landscape; });
    var allEqual = pdfAllSidesEqual();
    var isCustom = !!pdfOpts.customMargins || !allEqual;
    toggleGroup("#pdf-margin-presets [data-m]", "data-m", function (v) {
      if (v === "custom") return isCustom;
      return !isCustom && Number(v) === pdfOpts.marginTop;
    });
    if (pdfMarginRangeEl) {
      pdfMarginRangeEl.value = String(allEqual ? pdfOpts.marginTop : pdfOpts.marginMm);
    }
    if (pdfMarginValEl) {
      pdfMarginValEl.textContent = isCustom && !allEqual ? "自定义" : (pdfOpts.marginTop + " mm");
    }
    if (pdfMarginSidesEl) {
      pdfMarginSidesEl.classList.toggle("is-hidden", !isCustom);
    }
    if (pdfMarginCustomBtnEl) {
      pdfMarginCustomBtnEl.textContent = isCustom ? "收起四边距 ▴" : "分别调整上下左右 ▾";
    }
    if (pdfMtEl && document.activeElement !== pdfMtEl) pdfMtEl.value = String(pdfOpts.marginTop);
    if (pdfMbEl && document.activeElement !== pdfMbEl) pdfMbEl.value = String(pdfOpts.marginBottom);
    if (pdfMlEl && document.activeElement !== pdfMlEl) pdfMlEl.value = String(pdfOpts.marginLeft);
    if (pdfMrEl && document.activeElement !== pdfMrEl) pdfMrEl.value = String(pdfOpts.marginRight);

    var scalePct = Math.round(pdfOpts.scale * 100);
    if (pdfScaleRangeEl) pdfScaleRangeEl.value = String(scalePct);
    if (pdfScaleValEl) pdfScaleValEl.textContent = scalePct + "%";

    if (pdfShowTitleEl) pdfShowTitleEl.checked = !!pdfOpts.showTitle;
    if (pdfIncludeTocEl) pdfIncludeTocEl.checked = !!pdfOpts.includeToc;
    if (pdfHeaderFooterEl) pdfHeaderFooterEl.checked = !!pdfOpts.headerFooter;
    if (pdfRawHtmlEl) pdfRawHtmlEl.checked = !!pdfOpts.allowRawHtml;
    if (pdfSheetFrame) {
      pdfSheetFrame.classList.toggle("is-landscape", !!pdfOpts.landscape);
      var ratios = { A4: [210, 297], Letter: [216, 279], Legal: [216, 356], A5: [148, 210], A3: [297, 420] };
      var dim = ratios[pdfOpts.pageSize] || ratios.A4;
      pdfSheetFrame.style.aspectRatio = pdfOpts.landscape ? (dim[1] + " / " + dim[0]) : (dim[0] + " / " + dim[1]);
    }
    if (pdfPreviewMeta) {
      var marginSummary = allEqual
        ? (pdfOpts.marginTop + "mm")
        : (pdfOpts.marginTop + "/" + pdfOpts.marginRight + "/" + pdfOpts.marginBottom + "/" + pdfOpts.marginLeft + "mm");
      pdfPreviewMeta.textContent = pdfOpts.pageSize + " · " + (pdfOpts.landscape ? "横向" : "纵向")
        + " · 边距 " + marginSummary + " · " + scalePct + "%";
    }
  }

  function buildPdfPayload(isPreview) {
    return Object.assign({}, pdfOpts, {
      title: defaultPdfStem(),
      date: todayIso(),
      preview: !!isPreview
    });
  }

  function refreshPdfPreview(fillPath) {
    if (!pdfModalEl || pdfModalEl.classList.contains("is-hidden")) return;
    var payload = buildPdfPayload(true);
    api("/api/export/pdf-preview", payload).then(function (r) {
      if (!r || r.error) return;
      if (fillPath && pdfOutPathEl) {
        pdfOutPathEl.value = embedMode ? defaultPdfName() : (r.suggestedPath || defaultPdfName());
      }
      if (pdfPreviewFrame && typeof r.html === "string") {
        pdfPreviewFrame.srcdoc = r.html;
      }
    }).catch(function () {});
  }

  function schedulePdfPreview() {
    clearTimeout(pdfPreviewTimer);
    pdfPreviewTimer = setTimeout(function () { refreshPdfPreview(false); }, 160);
  }

  function openPdfModal() {
    if (!pdfModalEl) return;
    if (settingsOpen) closeSettings(true);
    if (pdfPathLabelEl) pdfPathLabelEl.textContent = embedMode ? "文件名" : "输出路径";
    if (pdfStatusEl) { pdfStatusEl.textContent = ""; pdfStatusEl.className = "pdf-status"; }
    if (pdfDoBtn) { pdfDoBtn.disabled = false; pdfDoBtn.textContent = "导出 PDF"; }
    if (pdfOutPathEl) pdfOutPathEl.value = defaultPdfName();
    setPdfTab("opts");
    syncPdfModalUi();
    pdfModalEl.className = "pdf-modal";
    pdfModalEl.setAttribute("aria-hidden", "false");
    syncModalBodyLock();
    if (pdfCloseEl) pdfCloseEl.focus({ preventScroll: true });
    refreshPdfPreview(true);
  }

  function closePdfModal() {
    if (!pdfModalEl || pdfModalEl.classList.contains("is-hidden")) return;
    pdfModalEl.className = "pdf-modal is-hidden";
    pdfModalEl.setAttribute("aria-hidden", "true");
    syncModalBodyLock();
    write.focus({ preventScroll: true });
  }

  window.__mdrsPdfDone = function (ok, msg) {
    if (pdfDoBtn) { pdfDoBtn.disabled = false; pdfDoBtn.textContent = "导出 PDF"; }
    if (pdfStatusEl) {
      pdfStatusEl.textContent = msg || (ok ? "已导出 PDF" : "导出失败");
      pdfStatusEl.className = "pdf-status " + (ok ? "is-ok" : "is-error");
    }
    if (ok) showToast(msg || "已导出 PDF");
  };

  function runPdfExport() {
    if (!pdfDoBtn) return;
    pdfDoBtn.disabled = true;
    pdfDoBtn.textContent = "正在生成 PDF…";
    if (pdfStatusEl) { pdfStatusEl.textContent = "正在渲染排版，请稍候…"; pdfStatusEl.className = "pdf-status"; }
    var target = pdfOutPathEl ? pdfOutPathEl.value.trim() : "";
    var payload = Object.assign(buildPdfPayload(false), {
      path: target,
      fileName: target || defaultPdfName()
    });
    if (embedMode && nativeBridge && nativeBridge.exportPdf) {
      var serialized = JSON.stringify(payload);
      requestAnimationFrame(function () {
        nativeBridge.exportPdf(serialized);
      });
      return;
    }
    api("/api/export/pdf", payload, { timeout: 60000 }).then(function (r) {
      pdfDoBtn.disabled = false;
      pdfDoBtn.textContent = "导出 PDF";
      if (!r || r.error) {
        if (pdfStatusEl) {
          pdfStatusEl.textContent = (r && r.error) || "导出失败";
          pdfStatusEl.className = "pdf-status is-error";
        }
        return;
      }
      var kb = r.size ? " (" + Math.max(1, Math.round(r.size / 1024)) + " KB)" : "";
      if (pdfStatusEl) {
        pdfStatusEl.textContent = "已导出：" + r.exported + kb;
        pdfStatusEl.className = "pdf-status is-ok";
      }
      showToast("PDF 已保存" + kb);
    }).catch(function () {
      pdfDoBtn.disabled = false;
      pdfDoBtn.textContent = "导出 PDF";
      if (pdfStatusEl) { pdfStatusEl.textContent = "导出失败：连接超时"; pdfStatusEl.className = "pdf-status is-error"; }
    });
  }

  if (pdfModalEl) {
    if (pdfCloseEl) pdfCloseEl.addEventListener("click", closePdfModal);
    pdfModalEl.addEventListener("mousedown", function (ev) {
      if (ev.target === pdfModalEl) closePdfModal();
    });
    if (pdfTabOptsEl) {
      pdfTabOptsEl.addEventListener("click", function () { setPdfTab("opts"); });
    }
    if (pdfTabPreviewEl) {
      pdfTabPreviewEl.addEventListener("click", function () { setPdfTab("preview"); });
    }
    if (pdfSizeSelEl) {
      pdfSizeSelEl.addEventListener("change", function () {
        pdfOpts.pageSize = pdfSizeSelEl.value || "A4";
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    }
    var pdfOrientBox = document.getElementById("pdf-orient");
    if (pdfOrientBox) {
      pdfOrientBox.addEventListener("click", function (ev) {
        var btn = ev.target.closest("button[data-land]");
        if (!btn) return;
        pdfOpts.landscape = btn.getAttribute("data-land") === "1";
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    }
    var pdfMarginPresetsBox = document.getElementById("pdf-margin-presets");
    if (pdfMarginPresetsBox) {
      pdfMarginPresetsBox.addEventListener("click", function (ev) {
        var btn = ev.target.closest("button[data-m]");
        if (!btn) return;
        var val = btn.getAttribute("data-m");
        if (val === "custom") {
          pdfOpts.customMargins = true;
        } else {
          applyUniformMargin(Number(val));
        }
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    }
    if (pdfMarginRangeEl) {
      pdfMarginRangeEl.addEventListener("input", function () {
        applyUniformMargin(Number(pdfMarginRangeEl.value));
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    }
    if (pdfMarginCustomBtnEl) {
      pdfMarginCustomBtnEl.addEventListener("click", function () {
        pdfOpts.customMargins = !pdfOpts.customMargins;
        savePdfOpts();
        syncPdfModalUi();
      });
    }
    [
      [pdfMtEl, "marginTop"],
      [pdfMbEl, "marginBottom"],
      [pdfMlEl, "marginLeft"],
      [pdfMrEl, "marginRight"]
    ].forEach(function (pair) {
      var input = pair[0];
      var key = pair[1];
      if (!input) return;
      input.addEventListener("input", function () {
        pdfOpts[key] = clampMarginMm(input.value, pdfOpts[key]);
        pdfOpts.marginMm = Math.round((pdfOpts.marginTop + pdfOpts.marginRight + pdfOpts.marginBottom + pdfOpts.marginLeft) / 4);
        pdfOpts.customMargins = true;
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    });
    if (pdfScaleRangeEl) {
      pdfScaleRangeEl.addEventListener("input", function () {
        var pct = Math.max(65, Math.min(140, Number(pdfScaleRangeEl.value) || 100));
        pdfOpts.scale = pct / 100;
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    }
    [
      [pdfShowTitleEl, "showTitle"],
      [pdfIncludeTocEl, "includeToc"],
      [pdfHeaderFooterEl, "headerFooter"],
      [pdfRawHtmlEl, "allowRawHtml"]
    ].forEach(function (pair) {
      if (!pair[0]) return;
      pair[0].addEventListener("change", function () {
        pdfOpts[pair[1]] = !!pair[0].checked;
        savePdfOpts();
        syncPdfModalUi();
        schedulePdfPreview();
      });
    });
    if (pdfDoBtn) pdfDoBtn.addEventListener("click", runPdfExport);
    var pdfBrowseBtn = document.getElementById("btn-pdf-browse");
    if (pdfBrowseBtn) {
      pdfBrowseBtn.addEventListener("click", function () {
        var cur = pdfOutPathEl ? pdfOutPathEl.value.trim() : "";
        var curDir = cur ? folderOf(cur) : "";
        var startDir = curDir || (state.meta && state.meta.path ? folderOf(state.meta.path) : "") || state.folder || "";
        var defName = (cur ? baseName(cur) : "") || defaultPdfName();
        pickNativeDialog(
          "/api/dialog/save-file",
          { dir: startDir, defaultName: defName, kind: "pdf" },
          { title: "选择 PDF 保存位置", label: "输出路径", value: cur || defName, placeholder: "export.pdf", confirmLabel: "确定" }
        ).then(function (picked) {
          if (picked && pdfOutPathEl) pdfOutPathEl.value = picked;
        });
      });
    }
    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape" && !pdfModalEl.classList.contains("is-hidden")) {
        if (dialogEl && dialogEl.className.indexOf("is-hidden") < 0) return;
        ev.preventDefault();
        ev.stopImmediatePropagation();
        closePdfModal();
      }
    }, true);
  }

  var exportPdfBtn = document.getElementById("btn-export-pdf");
  if (exportPdfBtn) {
    exportPdfBtn.addEventListener("click", openPdfModal);
  }
  var exportPngBtn = document.getElementById("btn-export-png");
  if (exportPngBtn) {
    exportPngBtn.addEventListener("click", function () {
      if (!embedMode) closeSettings(true);
      exportPng();
    });
  }
  var exportDocxBtn = document.getElementById("btn-export-docx");
  if (exportDocxBtn) {
    exportDocxBtn.addEventListener("click", function () {
      if (!embedMode) closeSettings(true);
      exportDocx();
    });
  }

  if (checkUpdateBtn) checkUpdateBtn.addEventListener("click", checkUpdate);

  // ----- theme picker lives in settings now -----
  var themeMode = "system"; // "system" | "light" | "dark"
  var themeModes = document.getElementById("theme-modes");
  if (themeModes) {
    themeModes.addEventListener("click", function (ev) {
      var btn = ev.target.closest("button[data-theme]");
      if (!btn) return;
      applyThemeMode(btn.getAttribute("data-theme"));
    });
  }

  function syncThemeModes() {
    if (!themeModes) return;
    var kids = themeModes.querySelectorAll("button[data-theme]");
    for (var i = 0; i < kids.length; i++) {
      kids[i].className = kids[i].getAttribute("data-theme") === themeMode ? "is-on" : "";
    }
  }
  syncThemeModes();
  showVersion();

  // ----- platform preferences: reading size, spellcheck, mobile quick bar -----

  var readScale = 1;
  var currentZoom = 17;

  function applyEffectiveFontSize() {
    var zoomRatio = currentZoom / 17;
    var effectiveScale = Math.round(readScale * zoomRatio * 1000) / 1000;
    document.documentElement.style.setProperty("--read-scale", String(effectiveScale));
    var base = (embedMode || window.innerWidth <= 768) ? 16 : 17;
    var px = Math.round(base * effectiveScale * 100) / 100;
    document.documentElement.style.setProperty("--write-fs", px + "px");
    write.style.fontSize = px + "px";
    var zBtn = document.getElementById("btn-zoom-reset");
    if (zBtn) zBtn.textContent = Math.round(effectiveScale * 100) + "%";
    if (typeof autoSizeInlineTitle === "function") autoSizeInlineTitle();
  }

  var DOC_WIDTHS = ["46rem", "60rem", "74rem", "100%"];
  var DEFAULT_DOC_WIDTH = "60rem";
  var docWidth = DEFAULT_DOC_WIDTH;

  function normalizeDocWidth(w) {
    var s = String(w || "").trim();
    return DOC_WIDTHS.indexOf(s) >= 0 ? s : DEFAULT_DOC_WIDTH;
  }

  function applyDocWidth(w) {
    if (embedMode) return;
    docWidth = normalizeDocWidth(w);
    document.documentElement.style.setProperty("--doc-width", docWidth);
    var btns = document.querySelectorAll("#doc-width-modes button[data-width]");
    for (var i = 0; i < btns.length; i++) {
      btns[i].classList.toggle("is-on", btns[i].getAttribute("data-width") === docWidth);
    }
    try { localStorage.setItem("mdrs.docWidth", docWidth); } catch (e) {}
    if (typeof autoSizeInlineTitle === "function") autoSizeInlineTitle();
  }

  function applyReadScale(v) {
    // Map legacy presets (0.9 / 1.1 / 1.2) to the updated steps if no exact match.
    var legacy = { "0.9": 0.85, "1.1": 1.15, "1.2": 1.3 };
    if (!document.querySelector('#font-scale [data-scale="' + v + '"]') && legacy[String(v)]) {
      v = legacy[String(v)];
    }
    readScale = v;
    applyEffectiveFontSize();
    var btns = document.querySelectorAll("#font-scale [data-scale]");
    for (var i = 0; i < btns.length; i++) {
      var on = Math.abs(Number(btns[i].getAttribute("data-scale")) - v) < 0.001;
      btns[i].classList.toggle("is-on", on);
    }
    try { localStorage.setItem("mdrs.readScale", String(v)); } catch (e) {}
  }

  var LXGW_STACK = '"LXGW WenKai Screen", "LXGW WenKai", "霞鹜文楷", "Kaiti SC", "STKaiti", "KaiTi", serif';
  var SOURCE_HAN_SERIF_STACK = '"Source Han Serif SC", "Source Han Serif CN", "Noto Serif SC", "Noto Serif CJK SC", "思源宋体 CN", "思源宋体", "Songti SC", "STSong", "SimSun", serif';
  var FONT_CATALOG = {
    ui: [
      { id: "system", name: "系统默认", desc: "跟随设备默认无衬线界面字体", css: '-apple-system, "Segoe UI", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif', sample: "设置 · 大纲 · 搜索与文件目录" },
      { id: "lxgw", name: "霞鹜文楷", badge: "推荐", desc: "温润清秀的开源中文楷体，兼顾界面美感与易读性", css: LXGW_STACK, sample: "一砚轻墨写尽思绪 · 点墨 Markdown" },
      { id: "source-han-serif", name: "思源宋体", desc: "开源出版级人文宋体，界面清雅沉稳、字形端庄", css: SOURCE_HAN_SERIF_STACK, sample: "一纸烟云 · 设置、大纲与文档目录" },
      { id: "sans", name: "现代无衬线", desc: "清晰凝练的现代几何黑体", css: '"Inter", "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", sans-serif', sample: "简洁利落的现代笔记工作区" },
      { id: "serif", name: "优雅衬线", desc: "古典报刊与图书式的典雅排版", css: '"Iowan Old Style", Georgia, "Songti SC", "Noto Serif CJK SC", serif', sample: "纸墨相映的古典阅读气质" },
      { id: "rounded", name: "柔和圆体", desc: "笔画圆润舒展，视觉更显轻松", css: '"SF Pro Rounded", "Hiragino Maru Gothic ProN", "PingFang SC", "Microsoft YaHei", system-ui, sans-serif', sample: "轻盈舒适的日常记录界面" }
    ],
    text: [
      { id: "theme", name: "跟随主题", desc: "随当前配色风格自动匹配最适合的正文字体", css: "", sample: "跟随「森苔护眼 / 油墨纸本 / 素笺暖白」等主题切换字体" },
      { id: "lxgw", name: "霞鹜文楷", badge: "推荐", desc: "开源纸书手写楷体，长文阅读柔和不刺眼", css: LXGW_STACK, sample: "春山如笑，静室闻香；于方寸屏幕间铺展一页暖纸。" },
      { id: "source-han-serif", name: "思源宋体", desc: "Adobe 与 Google 联合推出的开源宋体，适合沉浸式长文阅读", css: SOURCE_HAN_SERIF_STACK, sample: "山川风月入笔底，书卷沉香映案头。" },
      { id: "serif", name: "宋体衬线", desc: "传统书籍印刷感，适合长篇笔记与论文", css: '"Iowan Old Style", Georgia, "Songti SC", "Noto Serif CJK SC", "SimSun", serif', sample: "字句疏朗有度，保有纸质书卷的阅读韵味。" },
      { id: "sans", name: "黑体无衬线", desc: "横向平直清晰，屏幕小字号依旧锐利", css: '-apple-system, "Segoe UI", "PingFang SC", "Noto Sans CJK SC", "Microsoft YaHei", sans-serif', sample: "结构明晰，适合技术文档与高密度清单。" },
      { id: "kai", name: "系统楷体", desc: "调用设备本地预装楷体字库", css: '"Kaiti SC", "STKaiti", "KaiTi", "FangSong", serif', sample: "墨色浓淡相宜，兼具手写笔记的温度。" },
      { id: "mono", name: "等宽正文", desc: "所有字符等宽对齐，专注纯文本节奏", css: 'var(--mono)', sample: "Every character aligns on a crisp fixed grid." }
    ],
    mono: [
      { id: "jetbrains", name: "JetBrains Mono", badge: "内置", desc: "为编程与代码块优化，高字怀、易区分 0/O 与 1/l/I", css: '"JetBrains Mono", "Cascadia Code", Consolas, "Courier New", monospace', sample: "fn render(n: usize) -> bool { n != 0 && true }" },
      { id: "system", name: "系统等宽", desc: "遵循设备原生终端等宽字体", css: 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace', sample: "const view = parseBlocks(doc, range);" },
      { id: "classic", name: "经典等宽", desc: "老派打字机与经典控制台质感", css: '"Courier New", "Noto Sans Mono CJK SC", Consolas, monospace', sample: "SELECT id, title FROM notes WHERE dirty = 0;" }
    ]
  };

  var lxgwLoaded = false;
  function ensureLxgwWebfont() {
    if (lxgwLoaded) return;
    lxgwLoaded = true;
    var urls = [
      "https://npm.elemecdn.com/lxgw-wenkai-screen-webfont@1.7.0/style.css",
      "https://cdn.jsdelivr.net/npm/lxgw-wenkai-screen-webfont@1.7.0/style.css",
      "https://fastly.jsdelivr.net/npm/lxgw-wenkai-screen-webfont@1.7.0/style.css"
    ];
    var tryLoad = function (idx) {
      if (idx >= urls.length) return;
      var link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = urls[idx];
      link.onerror = function () {
        if (link.parentNode) link.parentNode.removeChild(link);
        tryLoad(idx + 1);
      };
      document.head.appendChild(link);
    };
    tryLoad(0);
  }

  var sourceHanSerifLoaded = false;
  function ensureSourceHanSerifWebfont() {
    if (sourceHanSerifLoaded) return;
    sourceHanSerifLoaded = true;
    var urls = [
      "https://fonts.loli.net/css2?family=Noto+Serif+SC:wght@400;500;600;700&display=swap",
      "https://fonts.googleapis.com/css2?family=Noto+Serif+SC:wght@400;500;600;700&display=swap"
    ];
    var tryLoad = function (idx) {
      if (idx >= urls.length) return;
      var link = document.createElement("link");
      link.rel = "stylesheet";
      link.href = urls[idx];
      link.onerror = function () {
        if (link.parentNode) link.parentNode.removeChild(link);
        tryLoad(idx + 1);
      };
      document.head.appendChild(link);
    };
    tryLoad(0);
  }

  var fontPrefs = { ui: "system", text: "theme", mono: "jetbrains" };

  function findFontItem(kind, id) {
    var list = FONT_CATALOG[kind] || [];
    var norm = (kind === "mono" && id === "default") ? "jetbrains" : id;
    for (var i = 0; i < list.length; i++) {
      if (list[i].id === norm) return list[i];
    }
    return list[0];
  }

  function applyFontPrefs(kind, val) {
    var item = findFontItem(kind, val);
    if (!item) return;
    fontPrefs[kind] = item.id;
    if (item.id === "lxgw") ensureLxgwWebfont();
    if (item.id === "source-han-serif") ensureSourceHanSerifWebfont();
    var rootStyle = document.documentElement.style;
    if (kind === "ui") {
      if (item.id === "system") rootStyle.removeProperty("--ui");
      else rootStyle.setProperty("--ui", item.css);
      try { localStorage.setItem("mdrs.fontUi", item.id); } catch (e) {}
    } else if (kind === "text") {
      if (item.id === "theme") rootStyle.removeProperty("--text");
      else rootStyle.setProperty("--text", item.css);
      try { localStorage.setItem("mdrs.fontText", item.id); } catch (e) {}
    } else if (kind === "mono") {
      if (item.id === "jetbrains") rootStyle.removeProperty("--mono");
      else rootStyle.setProperty("--mono", item.css);
      try { localStorage.setItem("mdrs.fontMono", item.id); } catch (e) {}
    }
    var chip = document.getElementById("val-font-" + kind);
    if (chip) {
      chip.textContent = item.name;
      chip.style.fontFamily = item.css || "";
    }
    if (typeof autoSizeInlineTitle === "function") autoSizeInlineTitle();
  }

  var activeFontPickerKind = "ui";
  var FONT_PICKER_META = {
    ui: { title: "选择界面字体", hint: "实时预览各字体用于菜单、标题栏与按钮的效果，点击即可应用" },
    text: { title: "选择正文字体", hint: "实时预览各字体用于 Markdown 编辑与长文阅读的效果" },
    mono: { title: "选择等宽字体", hint: "用于代码块、行内代码、表格与源码模式；JetBrains Mono 已内置离线支持" }
  };

  function renderFontPicker(kind) {
    activeFontPickerKind = kind;
    var listEl = document.getElementById("font-picker-list");
    var hintEl = document.getElementById("font-picker-hint");
    if (!listEl) return;
    var meta = FONT_PICKER_META[kind] || FONT_PICKER_META.ui;
    if (hintEl) hintEl.textContent = meta.hint;
    listEl.replaceChildren();
    var items = FONT_CATALOG[kind] || [];
    var current = fontPrefs[kind];
    items.forEach(function (item) {
      var on = item.id === current;
      var card = el("button", "font-card" + (on ? " is-on" : ""));
      card.setAttribute("type", "button");

      var head = el("div", "font-card-head");
      var title = el("span", "font-card-title", item.name);
      if (item.css) title.style.fontFamily = item.css;
      head.appendChild(title);
      if (item.badge) head.appendChild(el("span", "font-card-badge", item.badge));
      head.appendChild(el("span", "font-card-check", on ? "✓" : ""));
      card.appendChild(head);

      if (item.desc) card.appendChild(el("div", "font-card-desc", item.desc));
      var sample = el("div", "font-card-sample", item.sample);
      if (item.css) sample.style.fontFamily = item.css;
      card.appendChild(sample);

      card.addEventListener("click", function () {
        applyFontPrefs(kind, item.id);
        renderFontPicker(kind);
        showToast("已切换为「" + item.name + "」");
      });
      listEl.appendChild(card);
    });
  }

  function openFontPicker(kind) {
    if (kind === "ui" || kind === "text") {
      ensureLxgwWebfont();
      ensureSourceHanSerifWebfont();
    }
    var meta = FONT_PICKER_META[kind] || FONT_PICKER_META.ui;
    renderFontPicker(kind);
    openSetPage("font-picker", meta.title);
  }

  function applySpellcheck(on) {
    write.setAttribute("spellcheck", on ? "true" : "false");
    write.setAttribute("autocorrect", on ? "on" : "off");
    write.spellcheck = !!on;
    var cb = document.getElementById("opt-spell");
    if (cb) cb.checked = !!on;
    try { localStorage.setItem("mdrs.spellcheck", on ? "1" : "0"); } catch (e) {}
  }

  (function initPrefs() {
    var savedScale = 1;
    var savedSpell = null;
    var savedUiFont = "system";
    var savedTextFont = "theme";
    var savedMonoFont = "jetbrains";
    var savedWidth = DEFAULT_DOC_WIDTH;
    try {
      savedScale = Number(localStorage.getItem("mdrs.readScale")) || 1;
      savedSpell = localStorage.getItem("mdrs.spellcheck");
      savedUiFont = localStorage.getItem("mdrs.fontUi") || "system";
      savedTextFont = localStorage.getItem("mdrs.fontText") || "theme";
      savedMonoFont = localStorage.getItem("mdrs.fontMono") || "jetbrains";
      savedWidth = localStorage.getItem("mdrs.docWidth") || DEFAULT_DOC_WIDTH;
    } catch (e) {}
    applyFontPrefs("ui", savedUiFont);
    applyFontPrefs("text", savedTextFont);
    applyFontPrefs("mono", savedMonoFont);
    applyReadScale(savedScale);
    if (!embedMode) applyDocWidth(savedWidth);
    if (savedSpell === null) applySpellcheck(!embedMode);   // desktop: on, phone: off
    else applySpellcheck(savedSpell === "1");
  })();

  ["ui", "text", "mono"].forEach(function (kind) {
    var btn = document.getElementById("btn-font-" + kind);
    if (btn) btn.addEventListener("click", function () { openFontPicker(kind); });
  });
  var resetAppearanceBtn = document.getElementById("btn-reset-appearance");
  if (resetAppearanceBtn) {
    resetAppearanceBtn.addEventListener("click", function () {
      if (typeof applyStylePreset === "function") applyStylePreset(DEFAULT_STYLE);
      if (typeof applyUiStyle === "function") applyUiStyle(DEFAULT_UI_STYLE);
      if (typeof applyAccent === "function") applyAccent(DEFAULT_ACCENT);
      applyFontPrefs("ui", "system");
      applyFontPrefs("text", "theme");
      applyFontPrefs("mono", "jetbrains");
      applyReadScale(1);
      setZoom(17);
      applyThemeMode("system");
      if (!embedMode) applyDocWidth(DEFAULT_DOC_WIDTH);
      showToast("已恢复默认外观与字体");
    });
  }

  var optAutoSaveBox = document.getElementById("opt-autosave");
  if (optAutoSaveBox) {
    optAutoSaveBox.addEventListener("change", function () {
      setAutoSaveUi(optAutoSaveBox.checked);
      showToast(state.autosave ? "已开启自动保存" : "已关闭自动保存");
    });
  }

  var fontScaleBox = document.getElementById("font-scale");
  if (fontScaleBox) {
    fontScaleBox.addEventListener("click", function (ev) {
      var btn = ev.target.closest("button[data-scale]");
      if (!btn) return;
      applyReadScale(Number(btn.getAttribute("data-scale")) || 1);
    });
  }
  var docWidthBox = document.getElementById("doc-width-modes");
  if (docWidthBox && !embedMode) {
    docWidthBox.addEventListener("click", function (ev) {
      var btn = ev.target.closest("button[data-width]");
      if (!btn) return;
      applyDocWidth(btn.getAttribute("data-width"));
    });
  }
  var spellBox = document.getElementById("opt-spell");
  if (spellBox) {
    spellBox.addEventListener("change", function () { applySpellcheck(spellBox.checked); });
  }
  var readonlyBox = document.getElementById("opt-readonly");
  if (readonlyBox) {
    readonlyBox.addEventListener("change", function () { setReadonly(readonlyBox.checked, false); });
  }

  (function wirePasteSettings() {
    var pasteModalBox = document.getElementById("opt-paste-modal");
    var pasteModeSel = document.getElementById("opt-paste-mode");
    var pasteDirRow = document.getElementById("paste-dir-row");
    var pasteDirLabel = document.getElementById("paste-dir-label");
    var pasteDirSub = document.getElementById("paste-dir-sub");
    var pasteDirInput = document.getElementById("opt-paste-dir");
    var pasteDirBrowseBtn = document.getElementById("btn-paste-dir-browse");
    var pastePatternInput = document.getElementById("opt-paste-pattern");
    var pasteLinkBox = document.getElementById("paste-link-style");
    var pasteResetBtn = document.getElementById("btn-paste-reset");

    if (embedMode && pasteModeSel) {
      var customOpt = pasteModeSel.querySelector('option[value="custom"]');
      if (customOpt) customOpt.remove();
      if (pasteCfg.saveMode === "custom") pasteCfg.saveMode = "auto";
    }

    var syncPasteSettingsUi = function () {
      if (pasteModalBox) pasteModalBox.checked = !!pasteCfg.showModal;
      if (pasteModeSel) pasteModeSel.value = pasteCfg.saveMode;
      var showDir = pasteCfg.saveMode !== "auto";
      if (pasteDirRow) pasteDirRow.classList.toggle("is-hidden", !showDir);
      if (pasteDirBrowseBtn) pasteDirBrowseBtn.classList.toggle("is-hidden", embedMode || pasteCfg.saveMode !== "custom");
      if (pasteDirInput) {
        pasteDirInput.value = pasteCfg.saveDir || "";
        if (pasteCfg.saveMode === "custom") {
          pasteDirInput.placeholder = "例如 E:\\note\\assets";
          if (pasteDirLabel) pasteDirLabel.textContent = "自定义保存路径";
          if (pasteDirSub) pasteDirSub.textContent = "所有粘贴图片均存入该目录";
        } else if (pasteCfg.saveMode === "vault") {
          pasteDirInput.placeholder = "attachment";
          if (pasteDirLabel) pasteDirLabel.textContent = "工作区下子目录";
          if (pasteDirSub) pasteDirSub.textContent = "在当前工作区根目录下的子目录名称";
        } else {
          pasteDirInput.placeholder = "assets";
          if (pasteDirLabel) pasteDirLabel.textContent = "笔记同级子目录";
          if (pasteDirSub) pasteDirSub.textContent = "在当前笔记同级目录创建的文件夹名";
        }
      }
      if (pastePatternInput) pastePatternInput.value = pasteCfg.namePattern;
      if (pasteLinkBox) {
        var btns = pasteLinkBox.querySelectorAll("button[data-link-style]");
        for (var i = 0; i < btns.length; i++) {
          btns[i].classList.toggle("is-on", btns[i].getAttribute("data-link-style") === pasteCfg.linkStyle);
        }
      }
    };

    if (pasteModalBox) {
      pasteModalBox.addEventListener("change", function () {
        pasteCfg.showModal = !!pasteModalBox.checked;
        savePasteCfg();
      });
    }
    if (pasteModeSel) {
      pasteModeSel.addEventListener("change", function () {
        pasteCfg.saveMode = pasteModeSel.value;
        if (pasteCfg.saveMode === "sub" && (!pasteCfg.saveDir || /^[a-zA-Z]:[\\/]/.test(pasteCfg.saveDir))) {
          pasteCfg.saveDir = "assets";
        } else if (pasteCfg.saveMode === "vault" && (!pasteCfg.saveDir || /^[a-zA-Z]:[\\/]/.test(pasteCfg.saveDir))) {
          pasteCfg.saveDir = "attachment";
        }
        savePasteCfg();
        syncPasteSettingsUi();
      });
    }
    if (pasteDirInput) {
      var savePasteDirVal = function () {
        pasteCfg.saveDir = pasteDirInput.value.trim();
        savePasteCfg();
      };
      pasteDirInput.addEventListener("input", savePasteDirVal);
      pasteDirInput.addEventListener("change", savePasteDirVal);
    }
    if (pasteDirBrowseBtn && !embedMode) {
      pasteDirBrowseBtn.addEventListener("click", function () {
        var start = (pasteDirInput && pasteDirInput.value.trim()) || state.folder || "";
        pickNativeDialog("/api/dialog/open-folder", { dir: start }, {
          title: "选择粘贴图片默认保存目录",
          label: "文件夹路径",
          value: start,
          confirmLabel: "确定"
        }).then(function (chosen) {
          if (!chosen) return;
          pasteCfg.saveDir = chosen;
          savePasteCfg();
          syncPasteSettingsUi();
        });
      });
    }
    if (pastePatternInput) {
      var savePatternVal = function () {
        pasteCfg.namePattern = pastePatternInput.value.trim() || DEFAULT_PASTE_CFG.namePattern;
        savePasteCfg();
      };
      pastePatternInput.addEventListener("change", savePatternVal);
      pastePatternInput.addEventListener("blur", function () {
        if (!pastePatternInput.value.trim()) {
          pastePatternInput.value = DEFAULT_PASTE_CFG.namePattern;
          savePatternVal();
        }
      });
    }
    if (pasteLinkBox) {
      pasteLinkBox.addEventListener("click", function (ev) {
        var btn = ev.target.closest("button[data-link-style]");
        if (!btn) return;
        pasteCfg.linkStyle = btn.getAttribute("data-link-style") === "wiki" ? "wiki" : "markdown";
        savePasteCfg();
        syncPasteSettingsUi();
      });
    }
    if (pasteResetBtn) {
      pasteResetBtn.addEventListener("click", function () {
        pasteCfg = Object.assign({}, DEFAULT_PASTE_CFG);
        try { localStorage.removeItem("mdrs.pasteImgCfg"); } catch (e) {}
        syncPasteSettingsUi();
        showToast("已恢复图片粘贴与重命名默认设置");
      });
    }
    syncPasteSettingsUi();
  })();

  // ----- app preferences kept by the server (not per document) -----

  var trashKeepBtn = document.getElementById("trash-keep");
  var trashKeepValEl = document.getElementById("trash-keep-val");
  var appPrefs = { trashKeepDays: 30 };

  var TRASH_KEEP_OPTIONS = [
    {
      days: 3,
      label: "3 天",
      badge: "",
      desc: "高频清理，节省本地存储空间",
      icon: '<path d="M13 2L4 14h7l-1 8 9-12h-7l1-8z"/>'
    },
    {
      days: 7,
      label: "7 天",
      badge: "",
      desc: "保留一周，兼顾误删找回与整洁",
      icon: '<rect x="3" y="4" width="18" height="17" rx="2"/><path d="M8 2v4M16 2v4M3 10h18"/>'
    },
    {
      days: 30,
      label: "30 天",
      badge: "推荐",
      desc: "默认留足一个月缓冲期，省心稳妥",
      icon: '<path d="M12 2l7 4v6c0 5-3.5 8.5-7 10-3.5-1.5-7-5-7-10V6l7-4z"/><path d="M9 12l2 2 4-4"/>'
    },
    {
      days: 0,
      label: "永不清理",
      badge: "",
      desc: "仅在手动点击清空回收站时彻底删除",
      icon: '<path d="M18.178 8c5.096 0 5.096 8 0 8-5.095 0-7.133-8-12.739-8-4.585 0-4.585 8 0 8 5.606 0 7.644-8 12.74-8z"/>'
    }
  ];

  function trashKeepLabel(days) {
    return days === 0 ? "永不清理" : (days + " 天");
  }

  function applyPrefs(p) {
    if (!p) return;
    if (typeof p.trashKeepDays === "number") appPrefs.trashKeepDays = p.trashKeepDays;
    if (trashKeepValEl) trashKeepValEl.textContent = trashKeepLabel(appPrefs.trashKeepDays);
    if (trashKeepBtn) trashKeepBtn.setAttribute("data-value", String(appPrefs.trashKeepDays));
  }

  function openTrashKeepDialog() {
    var currentDays = appPrefs.trashKeepDays;
    showDialog({
      title: "回收站保留期限",
      actions: [{ label: "取消" }]
    });
    var bodyEl = document.getElementById("dialog-body");
    if (!bodyEl) return;
    bodyEl.replaceChildren();
    bodyEl.appendChild(el("div", "picker-sub", "超过所选保留期的回收站项目会在下次启动时自动清理"));
    var list = el("div", "picker-list");
    list.setAttribute("role", "radiogroup");
    list.setAttribute("aria-label", "回收站保留期限");

    TRASH_KEEP_OPTIONS.forEach(function (opt) {
      var active = opt.days === currentDays;
      var btn = el("button", "picker-opt" + (active ? " is-on" : ""));
      btn.setAttribute("type", "button");
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", active ? "true" : "false");

      var ico = document.createElement("span");
      ico.className = "picker-ico";
      ico.setAttribute("aria-hidden", "true");
      ico.innerHTML = '<svg viewBox="0 0 24 24">' + opt.icon + "</svg>";

      var main = el("span", "picker-main");
      var head = el("span", "picker-head");
      head.appendChild(el("span", "picker-name", opt.label));
      if (opt.badge) head.appendChild(el("span", "picker-badge", opt.badge));
      main.appendChild(head);
      main.appendChild(el("span", "picker-desc", opt.desc));

      var check = document.createElement("span");
      check.className = "picker-check";
      check.setAttribute("aria-hidden", "true");
      if (active) {
        check.innerHTML = '<svg viewBox="0 0 16 16"><path d="M3.5 8.5l3 3 6-6.5"/></svg>';
      }

      btn.appendChild(ico);
      btn.appendChild(main);
      btn.appendChild(check);

      btn.addEventListener("click", function () {
        var prevDays = appPrefs.trashKeepDays;
        hideDialog();
        if (opt.days === prevDays) return;
        applyPrefs({ trashKeepDays: opt.days });
        api("/api/prefs", { trashKeepDays: opt.days }).then(function (r) {
          if (!r || r.error) {
            applyPrefs({ trashKeepDays: prevDays });
            showToast("保存失败：" + ((r && r.error) || "网络或服务错误"));
            return;
          }
          if (r.prefs) applyPrefs(r.prefs);
          showToast(opt.days === 0 ? "回收站不再自动清理" : "回收站保留 " + opt.days + " 天");
        });
      });

      list.appendChild(btn);
    });
    bodyEl.appendChild(list);
  }

  if (trashKeepBtn) {
    trashKeepBtn.addEventListener("click", openTrashKeepDialog);
  }

  if (!embedMode) {
    window.addEventListener("wheel", function (ev) {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      var step = ev.deltaY < 0 ? 0.85 : -0.85;
      setZoom(currentZoom + step);
    }, { passive: false });
  }

  // Mobile quick bar: keep the caret where it is (preventDefault on mousedown)
  var mobileBar = document.getElementById("mobile-bar");
  function currentLineHeadingLevel() {
    var pos = caretPos();
    var row = lineRow(pos.line);
    if (!row) return 0;
    var m = /^[ \t]*(#{1,6})[ \t]+/.exec(rowText(row));
    return m ? Math.min(5, m[1].length) : 0;
  }
  function syncQbarHeadingLabel() {
    var hBtn = document.getElementById("qbar-heading");
    if (!hBtn) return;
    var lvl = currentLineHeadingLevel();
    hBtn.textContent = lvl > 0 ? ("H" + lvl) : "H1";
  }
  if (mobileBar) {
    mobileBar.addEventListener("mousedown", function (ev) { ev.preventDefault(); });
    mobileBar.addEventListener("click", function (ev) {
      var btn = ev.target.closest("button[data-cmd]");
      if (!btn) return;
      if (state.readonly) { showToast("当前为只读模式"); return; }
      if (btn.id === "qbar-heading") {
        // Walk 0 -> 1 -> 2 -> 3 -> 4 -> 5 -> 0 based on the actual active line.
        var curLvl = currentLineHeadingLevel();
        var nextLvl = curLvl >= 5 ? 0 : (curLvl + 1);
        setHeading(nextLvl);
        btn.textContent = nextLvl > 0 ? ("H" + nextLvl) : "正文";
        return;
      }
      runCommand(btn.getAttribute("data-cmd"));
    });
    document.addEventListener("selectionchange", syncQbarHeadingLabel);
  }

  // Any http link — in the document or in the settings sheet — must leave for
  // the real browser; inside the WebView it would replace the editor.
  if (embedMode && nativeBridge && nativeBridge.openExternal) {
    document.addEventListener("click", function (ev) {
      var a = ev.target.closest && ev.target.closest('a[href]');
      if (!a) return;
      var href = a.getAttribute("href") || "";
      if (!/^https?:\/\//i.test(href)) return;
      ev.preventDefault();
      ev.stopPropagation();
      nativeBridge.openExternal(href);
    }, true);
  }

  // swipe left on the drawer to close it
  (function () {
    var side = document.getElementById("sidebar");
    if (!side) return;
    var startX = 0, startY = 0, tracking = false;
    side.addEventListener("touchstart", function (ev) {
      if (!ev.touches || !ev.touches.length) return;
      startX = ev.touches[0].clientX;
      startY = ev.touches[0].clientY;
      tracking = true;
    }, { passive: true });
    side.addEventListener("touchmove", function (ev) {
      if (!tracking || !ev.touches || !ev.touches.length) return;
      var dx = ev.touches[0].clientX - startX;
      var dy = Math.abs(ev.touches[0].clientY - startY);
      if (dx < -60 && dy < 50) {
        tracking = false;
        side.className = "is-hidden";
        syncBackdrop();
      }
    }, { passive: true });
    side.addEventListener("touchend", function () { tracking = false; }, { passive: true });
  })();

  document.getElementById("btn-settings").addEventListener("click", toggleSettings);
  document.getElementById("settings-close").addEventListener("click", function () { closeSettings(true); });
  settingsEl.addEventListener("mousedown", function (ev) {
    if (ev.target === settingsEl) closeSettings(true);      // click on the backdrop
  });

  // rows with › push a detail page; the back arrow pops it
  var setNavs = document.querySelectorAll(".set-nav[data-page]");
  for (var sn = 0; sn < setNavs.length; sn++) {
    setNavs[sn].addEventListener("click", function (ev) {
      var btn = ev.currentTarget;
      openSetPage(btn.getAttribute("data-page"), btn.getAttribute("data-title"));
    });
  }
  var desktopSetNav = document.getElementById("desktop-set-nav");
  if (desktopSetNav) {
    desktopSetNav.addEventListener("click", function (ev) {
      var btn = ev.target && ev.target.closest ? ev.target.closest("button[data-dset]") : null;
      if (!btn) return;
      var tab = btn.getAttribute("data-dset");
      if (!tab || tab === "general") {
        resetSetPages();
        return;
      }
      openSetPage(tab, DESKTOP_TITLES[tab] || "设置");
    });
  }
  var setBackEl = document.getElementById("set-back");
  if (setBackEl) setBackEl.addEventListener("click", popSetPage);

  // Esc pops the subpage or closes the dialog; higher overlays consume Esc first.
  document.addEventListener("keydown", function (ev) {
    if (ev.key === "Escape" && settingsOpen && !recordingCmd) {
      if ((quickEl && quickEl.className.indexOf("is-hidden") < 0)
        || (dialogEl && dialogEl.className.indexOf("is-hidden") < 0)
        || (pdfModalEl && pdfModalEl.className.indexOf("is-hidden") < 0)
        || (imgModalEl && imgModalEl.className.indexOf("is-hidden") < 0)) return;
      ev.preventDefault();
      ev.stopImmediatePropagation();
      closeSettings(false);
    }
  }, true);

  document.getElementById("tab-files").addEventListener("click", function () {
    openPanel("files");
    renderTree();
  });
  document.getElementById("btn-open-folder").addEventListener("click", openFolder);
  var newFileBtn = document.getElementById("btn-new-file");
  if (newFileBtn) newFileBtn.addEventListener("click", function (ev) {
    // the menu closes on any document click; this one must not close it
    ev.stopPropagation();
    openNewMenu(newFileBtn);
  });
  function setSort(key) {
    state.sortBy = key;
    localStorage.setItem("mdrs.sort", key);
    renderTree();
  }

  var sortBtn = document.getElementById("btn-sort");
  if (sortBtn) {
    sortBtn.addEventListener("click", function (ev) {
      ev.stopPropagation();
      var box = sortBtn.getBoundingClientRect();
      var tick = function (key) { return state.sortBy === key ? "\u2713 " : "\u2003"; };
      showCtxMenu(box.left, box.bottom + 6, [
        [tick("name") + "名称 A", function () { setSort("name"); }],
        [tick("name-desc") + "名称 Z", function () { setSort("name-desc"); }],
        [tick("time") + "最近修改", function () { setSort("time"); }]
      ]);
    });
  }

  var filterInput = document.getElementById("files-filter");
  var filterClear = document.getElementById("files-filter-clear");
  if (filterInput) {
    var syncFilterUi = function () {
      state.treeFilter = filterInput.value.trim().toLowerCase();
      if (filterClear) filterClear.classList.toggle("is-hidden", !filterInput.value);
      renderTree();
    };
    filterInput.addEventListener("input", syncFilterUi);
    filterInput.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape") {
        filterInput.value = "";
        syncFilterUi();
        filterInput.blur();
      }
    });
    if (filterClear) {
      filterClear.addEventListener("click", function () {
        filterInput.value = "";
        syncFilterUi();
        filterInput.focus();
      });
    }
  }

  filesRoot.addEventListener("click", function (ev) {
    // A touch hold already decided what happens (move, or the row menu); the
    // click the browser synthesises afterwards must not open/toggle as well.
    if (touchHoldAt && Date.now() - touchHoldAt < 700) {
      ev.stopPropagation();
      ev.preventDefault();
      return;
    }
    var unBtn = ev.target.closest && ev.target.closest("[data-unpin]");
    if (unBtn) {
      ev.stopPropagation();
      setPinned(unBtn.getAttribute("data-unpin"), false);
      return;
    }
    var pinRow = ev.target.closest && ev.target.closest("[data-pin]");
    if (pinRow) {
      ev.stopPropagation();
      var pin = null;
      for (var pi = 0; pi < (state.pins || []).length; pi++) {
        if (state.pins[pi].path === pinRow.getAttribute("data-pin")) pin = state.pins[pi];
      }
      if (!pin || !pin.exists) { showToast("这个文件已经不在了"); return; }
      closeSidebarOnMobile();
      if (pin.isDir) openFolderInTree(pin.path);
      else openPath(pin.path);
      return;
    }
    var renBtn = ev.target.closest && ev.target.closest("[data-rename]");
    if (renBtn) {
      ev.stopPropagation();
      renameFileEntry(renBtn.getAttribute("data-rename"));
      return;
    }
    var delBtn = ev.target.closest && ev.target.closest("[data-delete]");
    if (delBtn) {
      ev.stopPropagation();
      deleteFileEntry(delBtn.getAttribute("data-delete"));
      return;
    }
    var moreBtn = ev.target.closest && ev.target.closest("[data-more]");
    if (moreBtn) {
      ev.stopPropagation();
      var box = moreBtn.getBoundingClientRect();
      var wrapEl = moreBtn.closest(".tree-file-wrap");
      var dirRow = wrapEl ? wrapEl.querySelector(".tree-row") : null;
      if (dirRow) showTreeMenu(box.left, box.bottom + 4, dirRow);
      return;
    }
    var dirRow = ev.target.closest(".tree-row[data-dir]");
    if (dirRow) {
      var dirPath = dirRow.getAttribute("data-dir");
      state.expanded[dirPath] = !state.expanded[dirPath];
      if (state.expanded[dirPath] && !state.treeCache[dirPath]) loadDir(dirPath).then(renderTree);
      else renderTree();
      return;
    }
    var fileRow = ev.target.closest(".tree-row[data-file]");
    if (fileRow) {
      closeSidebarOnMobile();
      var targetFile = fileRow.getAttribute("data-file");
      if (fileRow.getAttribute("data-image") === "1" || isImagePath(targetFile)) {
        openImagePreview(targetFile);
      } else {
        openPath(targetFile);
      }
    }
  });

  quickInput.addEventListener("input", function () {
    quickActive = 0;
    renderQuick();
  });
  quickInput.addEventListener("keydown", function (ev) {
    var rows = quickList.querySelectorAll(".quick-row");
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      if (!rows.length) return;
      quickActive = (quickActive + (ev.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
      for (var i = 0; i < rows.length; i++) rows[i].className = "quick-row" + (i === quickActive ? " is-active" : "");
      rows[quickActive].scrollIntoView({ block: "nearest" });
      return;
    }
    if (ev.key === "Enter") { ev.preventDefault(); chooseQuick(); return; }
    if (ev.key === "Escape") { ev.preventDefault(); ev.stopImmediatePropagation(); closeQuick(); }
  });
  document.addEventListener("keydown", function (ev) {
    if (ev.key === "Escape" && quickEl && quickEl.className.indexOf("is-hidden") < 0) {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      closeQuick();
    }
  }, true);
  quickList.addEventListener("click", function (ev) {
    var row = ev.target.closest(".quick-row");
    if (row) openPath(row.getAttribute("data-path"));
  });
  quickEl.addEventListener("mousedown", function (ev) {
    if (ev.target === quickEl) closeQuick();
  });

  document.getElementById("kmap-filter").addEventListener("input", renderKeymap);
  document.getElementById("kmap-list").addEventListener("click", function (ev) {
    var keyBtn = ev.target.closest(".kmap-key");
    if (keyBtn) {
      recordingCmd = keyBtn.getAttribute("data-cmd");
      kmapHint("按下新的组合键（Esc 取消，Backspace 清除绑定）", false);
      renderKeymap();
      return;
    }
    var resetBtn = ev.target.closest(".kmap-reset");
    if (resetBtn) {
      var id = resetBtn.getAttribute("data-reset");
      state.keymap[id] = (state.keymapDefaults && state.keymapDefaults[id]) || "";
      saveKeymap();
    }
  });
  document.getElementById("kmap-reset").addEventListener("click", function () {
    loadKeymapDefaults().then(function () {
      state.keymap = JSON.parse(JSON.stringify(state.keymapDefaults || {}));
      rebuildKeyIndex();
      saveKeymap();
    });
  });

  document.getElementById("tab-outline").addEventListener("click", function () { openPanel("outline"); });
  document.getElementById("tab-search").addEventListener("click", function () {
    openPanel("search");
    qInput.focus();
  });

  document.getElementById("btn-side").addEventListener("click", function () {
    toggleSidebar();
  });
  document.getElementById("btn-open").addEventListener("click", openFile);
  document.getElementById("btn-save").addEventListener("click", save);
  document.getElementById("btn-export").addEventListener("click", exportHtml);
  var pdfBtn = document.getElementById("btn-pdf");
  if (pdfBtn) pdfBtn.addEventListener("click", openPdfModal);
  var pngBtn = document.getElementById("btn-png");
  if (pngBtn) pngBtn.addEventListener("click", exportPng);
  var docxBtn = document.getElementById("btn-docx");
  if (docxBtn) docxBtn.addEventListener("click", exportDocx);
  var autoSaveBtn = document.getElementById("btn-autosave");
  if (autoSaveBtn) autoSaveBtn.addEventListener("click", function () { setAutoSaveUi(!state.autosave); });
  sourceBtn.addEventListener("click", toggleSource);

  // ----- context / quick-insert menu -----
  var ctxMenu = document.getElementById("ctx-menu");
  var CTX_ITEMS = [
    { label: "粗体 (**)", fn: function () { toggleWrap("**"); } },
    { label: "斜体 (*)", fn: function () { toggleWrap("*"); } },
    { label: "行内代码 (`)", fn: function () { toggleWrap(TICK); } },
    { label: "高亮 (==)", fn: function () { toggleWrap("=="); } },
    { sep: true },
    { label: "插入 3×3 表格", fn: function () { insertMultiline("| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n| 内容 | 内容 | 内容 |"); } },
    { label: "插入代码块", fn: function () { toggleFence(); } },
    { label: "插入数学公式块 ($$)", fn: function () { insertMultiline("$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$"); } },
    { label: "插入任务列表", fn: function () { toggleList("task"); } },
    { label: "插入目录 ([TOC])", fn: function () { insertMultiline("[TOC]"); } },
    { label: "插入水平分隔线", fn: function () { insertMultiline("---"); } }
  ];

  function hideCtxMenu() {
    if (ctxMenu) {
      ctxMenu.className = "ctx-menu is-hidden";
      ctxMenu.setAttribute("aria-hidden", "true");
    }
  }

  write.addEventListener("contextmenu", function (ev) {
    if (embedMode) {
      // Android fires contextmenu for a long press; the line menu owns that
      // gesture, so suppress the desktop insert menu here.
      ev.preventDefault();
      var lrow = ev.target.closest && ev.target.closest(".md-line");
      if (lrow) showLineMenu(ev.clientX, ev.clientY, parseInt(lrow.getAttribute("data-n"), 10));
      return;
    }
    if (!ctxMenu || state.table || state.readonly) return;
    ev.preventDefault();
    ctxMenu.replaceChildren();
    CTX_ITEMS.forEach(function (item) {
      if (item.sep) {
        ctxMenu.appendChild(el("div", "ctx-sep"));
        return;
      }
      var b = el("button", "ctx-item", item.label);
      b.setAttribute("type", "button");
      b.addEventListener("mousedown", function (e) {
        e.preventDefault();
        e.stopPropagation();
        hideCtxMenu();
        item.fn();
      });
      ctxMenu.appendChild(b);
    });
    positionFloatingMenu(ctxMenu, ev.clientX, ev.clientY);
  });

  document.addEventListener("click", function (ev) {
    if (ctxMenu && !ctxMenu.contains(ev.target)) hideCtxMenu();
  });
  document.addEventListener("keydown", function (ev) {
    if (ev.key === "Escape") {
      hideCtxMenu();
      hideLineMenu();
      hideTreeMenu();
      if (dialogEl && dialogEl.className.indexOf("is-hidden") < 0) hideDialog();
    }
  });

  // ----- slash command menu (/), style presets & text zoom -----
  var slashMenu = document.getElementById("slash-menu");
  var slashItems = [];
  var slashActive = 0;

  var SLASH_COMMANDS = [
    { key: "h1", label: "一级标题", hint: "# ", text: "# " },
    { key: "h2", label: "二级标题", hint: "## ", text: "## " },
    { key: "h3", label: "三级标题", hint: "### ", text: "### " },
    { key: "task", label: "任务列表", hint: "- [ ]", text: "- [ ] " },
    { key: "bullet", label: "无序列表", hint: "- ", text: "- " },
    { key: "ordered", label: "有序列表", hint: "1. ", text: "1. " },
    { key: "table", label: "3×3 表格", hint: "|a|b|", text: "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n| 内容 | 内容 | 内容 |" },
    { key: "code", label: "代码块", hint: "```", text: "```rust\n\n```" },
    { key: "mermaid", label: "Mermaid 图表", hint: "mermaid", text: "```mermaid\ngraph LR\n  A[开始] --> B{判断}\n  B -->|是| C[完成]\n  B -->|否| D[重试]\n```" },
    { key: "math", label: "数学公式块", hint: "$$", text: "$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$" },
    { key: "note", label: "提示框 (Note)", hint: "[!NOTE]", text: "> [!NOTE]\n> " },
    { key: "tip", label: "技巧框 (Tip)", hint: "[!TIP]", text: "> [!TIP]\n> " },
    { key: "warning", label: "警告框 (Warning)", hint: "[!WARNING]", text: "> [!WARNING]\n> " },
    { key: "caution", label: "危险框 (Caution)", hint: "[!CAUTION]", text: "> [!CAUTION]\n> " },
    { key: "wiki", label: "双链笔记 (WikiLink)", hint: "[[]]", text: "[[另一篇笔记]]" },
    { key: "toc", label: "文档目录", hint: "[TOC]", text: "[TOC]" },
    { key: "hr", label: "水平分隔线", hint: "---", text: "---" }
  ];

  function hideSlashMenu() {
    if (slashMenu) {
      slashMenu.className = "ctx-menu slash-menu is-hidden";
      slashMenu.setAttribute("aria-hidden", "true");
    }
    slashItems = [];
  }

  function applySlashItem(item) {
    if (state.readonly) { hideSlashMenu(); return; }
    var pos = caretPos();
    var row = lineRow(pos.line);
    hideSlashMenu();
    if (!row) return;
    var lines = readText().split("\n");
    var srcIdx = srcLine(pos.line);
    var repParts = item.text.split("\n");
    lines.splice.apply(lines, [srcIdx, 1].concat(repParts));
    var targetLine = srcIdx + repParts.length - 1;
    var targetCol = repParts[repParts.length - 1].length;
    if (item.key === "code") { targetLine = srcIdx + 1; targetCol = 0; }
    submitText(lines.join("\n"), { line: targetLine, col: targetCol });
  }

  function updateSlashMenu() {
    if (!slashMenu || state.table || state.source || composing) { hideSlashMenu(); return; }
    var pos = caretPos();
    var row = lineRow(pos.line);
    if (!row) { hideSlashMenu(); return; }
    var txt = rowText(row);
    var m = /^\/([a-zA-Z0-9]*)$/.exec(txt);
    if (!m) { hideSlashMenu(); return; }
    var q = m[1].toLowerCase();
    slashItems = SLASH_COMMANDS.filter(function (c) {
      return !q || c.key.indexOf(q) >= 0 || c.label.toLowerCase().indexOf(q) >= 0;
    });
    if (!slashItems.length) { hideSlashMenu(); return; }
    slashActive = Math.min(slashActive, slashItems.length - 1);
    slashMenu.replaceChildren();
    slashItems.forEach(function (item, idx) {
      var b = el("button", "ctx-item" + (idx === slashActive ? " is-active" : ""), item.label);
      b.setAttribute("type", "button");
      b.appendChild(el("span", "ctx-hint", item.hint));
      b.addEventListener("mousedown", function (e) {
        e.preventDefault();
        e.stopPropagation();
        applySlashItem(item);
      });
      slashMenu.appendChild(b);
    });
    var rect = row.getBoundingClientRect();
    slashMenu.className = "ctx-menu slash-menu";
    slashMenu.setAttribute("aria-hidden", "false");
    var vp = getViewportSize();
    var mw = slashMenu.offsetWidth || 220;
    var mh = slashMenu.offsetHeight || 260;
    var left = Math.max(12, Math.min(rect.left + 12, vp.w - mw - 12));
    var spaceBelow = vp.h - rect.bottom - 8;
    var top = (spaceBelow < mh && rect.top > mh + 8)
      ? Math.max(8, rect.top - mh - 4)
      : Math.max(8, Math.min(rect.bottom + 4, vp.h - mh - 8));
    slashMenu.style.left = left + "px";
    slashMenu.style.top = top + "px";
    var actEl = slashMenu.querySelector(".ctx-item.is-active");
    if (actEl && actEl.scrollIntoView) actEl.scrollIntoView({ block: "nearest" });
  }

  function highlightSlashActive() {
    if (!slashMenu) return;
    var kids = slashMenu.querySelectorAll(".ctx-item");
    for (var i = 0; i < kids.length; i++) {
      kids[i].classList.toggle("is-active", i === slashActive);
    }
    if (kids[slashActive] && kids[slashActive].scrollIntoView) {
      kids[slashActive].scrollIntoView({ block: "nearest" });
    }
  }

  if (scroller) {
    scroller.addEventListener("scroll", function () {
      if (slashMenu && !slashMenu.classList.contains("is-hidden")) hideSlashMenu();
    }, { passive: true });
  }

  write.addEventListener("input", function () {
    setTimeout(updateSlashMenu, 10);
  });

  write.addEventListener("keydown", function (ev) {
    if (!slashItems.length || !slashMenu || slashMenu.classList.contains("is-hidden")) return;
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      slashActive = (slashActive + (ev.key === "ArrowDown" ? 1 : -1) + slashItems.length) % slashItems.length;
      highlightSlashActive();
    } else if (ev.key === "Enter" || ev.key === "Tab") {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      applySlashItem(slashItems[slashActive]);
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopImmediatePropagation();
      hideSlashMenu();
    }
  }, true);

  document.addEventListener("mousedown", function (ev) {
    if (slashMenu && !slashMenu.contains(ev.target)) hideSlashMenu();
  });

  // ----- appearance style (paper / neutral / ocean / contrast) -----
  //
  // The attribute goes on <html>, so the page background painted on that
  // element follows too; app.css turns each preset into a plain set of
  // variable overrides, with its own dark values.

  var DEFAULT_STYLE = embedMode ? "paper" : "everforest";
  var DEFAULT_UI_STYLE = embedMode ? "inkline" : "classic";
  var DEFAULT_ACCENT = embedMode ? "crimson" : "default";

  var STYLE_PRESETS = [
    "everforest", "flexoki", "rosepine", "catppuccin", "lapis", "nord",
    "paper", "neutral", "ocean", "contrast"
  ];
  var MOBILE_STYLE_PRESETS = ["paper", "neutral", "ocean", "contrast"];
  // Preset ids shipped by older builds. Every read goes through this map before
  // validation, so a value saved back then keeps working and is rewritten to
  // the new id on the next apply.
  var STYLE_ALIASES = {
    craft: "paper",
    notion: "neutral",
    feishu: "ocean",
    obsidian: "contrast"
  };
  var styleSelect = document.getElementById("sel-style");
  var styleModes = document.getElementById("style-modes");

  function syncStyleModes(styleName) {
    if (!styleModes) return;
    var kids = styleModes.querySelectorAll("button[data-style]");
    for (var i = 0; i < kids.length; i++) {
      kids[i].classList.toggle("is-on", kids[i].getAttribute("data-style") === styleName);
    }
  }

  // Unknown or legacy name -> a preset that really exists in app.css, so a
  // stale localStorage value can never leave the page unstyled.
  function normalizeStyle(styleName) {
    var key = String(styleName || "").trim().toLowerCase();
    if (Object.prototype.hasOwnProperty.call(STYLE_ALIASES, key)) key = STYLE_ALIASES[key];
    return STYLE_PRESETS.indexOf(key) >= 0 ? key : DEFAULT_STYLE;
  }

  var STYLE_LABELS = {
    everforest: "森苔护眼",
    flexoki: "油墨纸本",
    rosepine: "松烟玫瑰",
    catppuccin: "拿铁摩卡",
    lapis: "青金石",
    nord: "极光冷灰",
    paper: "素笺暖白",
    neutral: "留白极简",
    ocean: "晴海蔚蓝",
    contrast: "曜紫星夜"
  };
  var THEME_MODE_LABELS = { system: "跟随系统", light: "浅色", dark: "深色" };
  var UI_STYLES = ["classic", "inkline", "editorial", "soft", "blueprint"];
  var uiStyle = DEFAULT_UI_STYLE;
  var UI_STYLE_LABELS = { classic: "", inkline: "墨刻", editorial: "刊印", soft: "柔塑", blueprint: "蓝图" };
  var ACCENT_PRESETS = ["default", "crimson", "cobalt", "amber", "teal", "ink"];
  var accentMode = DEFAULT_ACCENT;
  var ACCENT_LABELS = { default: "", crimson: "朱红", cobalt: "钴蓝", amber: "琥珀黄", teal: "青蓝", ink: "纯墨" };

  var uiStyleModes = document.getElementById("ui-style-modes");
  var accentModes = document.getElementById("accent-modes");
  var btnAccentAuto = document.getElementById("btn-accent-auto");

  function normalizeUiStyle(name) {
    var key = String(name || "").trim().toLowerCase();
    if (key === "manga") key = "inkline";
    if (key === "glass") key = "classic";
    return UI_STYLES.indexOf(key) >= 0 ? key : DEFAULT_UI_STYLE;
  }

  function normalizeAccent(name) {
    var key = String(name || "").trim().toLowerCase();
    return ACCENT_PRESETS.indexOf(key) >= 0 ? key : DEFAULT_ACCENT;
  }

  function syncUiStyleModes(mode) {
    if (!uiStyleModes) return;
    var kids = uiStyleModes.querySelectorAll("button[data-ui-style]");
    for (var i = 0; i < kids.length; i++) {
      var active = kids[i].getAttribute("data-ui-style") === mode;
      kids[i].classList.toggle("is-on", active);
      kids[i].setAttribute("aria-checked", active ? "true" : "false");
    }
  }

  function syncAccentModes(name) {
    if (btnAccentAuto) {
      btnAccentAuto.classList.toggle("is-on", name === "default");
    }
    if (!accentModes) return;
    var kids = accentModes.querySelectorAll("button[data-accent]");
    for (var i = 0; i < kids.length; i++) {
      var active = kids[i].getAttribute("data-accent") === name;
      kids[i].classList.toggle("is-on", active);
      kids[i].setAttribute("aria-checked", active ? "true" : "false");
    }
  }

  function syncAppearanceSummary() {
    var elSummary = document.getElementById("val-appearance");
    if (!elSummary) return;
    var curStyle = document.documentElement.getAttribute("data-theme-style") || DEFAULT_STYLE;
    var curTheme = (typeof themeMode === "string" && THEME_MODE_LABELS[themeMode]) ? THEME_MODE_LABELS[themeMode] : "跟随系统";
    var parts = [curTheme];
    if (UI_STYLE_LABELS[uiStyle]) parts.push(UI_STYLE_LABELS[uiStyle]);
    parts.push(STYLE_LABELS[curStyle] || STYLE_LABELS[DEFAULT_STYLE] || "森苔护眼");
    if (accentMode !== "default" && ACCENT_LABELS[accentMode]) parts.push(ACCENT_LABELS[accentMode]);
    elSummary.textContent = parts.join(" · ");
  }

  function applyUiStyle(mode) {
    var s = normalizeUiStyle(mode);
    uiStyle = s;
    if (s !== "classic") {
      document.documentElement.setAttribute("data-ui-style", s);
    } else {
      document.documentElement.removeAttribute("data-ui-style");
    }
    syncUiStyleModes(s);
    syncAppearanceSummary();
    try { localStorage.setItem("mdrs.uiStyle", s); } catch (e) {}
    if (typeof syncNativeChrome === "function") {
      syncNativeChrome(document.body.getAttribute("data-theme") === "dark");
    }
    if (typeof rerenderMermaidBlocks === "function") rerenderMermaidBlocks();
  }

  function applyAccent(name) {
    var a = normalizeAccent(name);
    accentMode = a;
    if (a !== "default") {
      document.documentElement.setAttribute("data-accent", a);
    } else {
      document.documentElement.removeAttribute("data-accent");
    }
    syncAccentModes(a);
    syncAppearanceSummary();
    try {
      localStorage.setItem("mdrs.accent", a);
    } catch (e) {}
    if (typeof syncNativeChrome === "function") {
      syncNativeChrome(document.body.getAttribute("data-theme") === "dark");
    }
    if (typeof rerenderMermaidBlocks === "function") rerenderMermaidBlocks();
  }

  function applyStylePreset(styleName) {
    var s = normalizeStyle(styleName);
    document.documentElement.setAttribute("data-theme-style", s);
    // kept in sync for older shells that still read the body attribute
    document.body.setAttribute("data-style", s);
    if (styleSelect) styleSelect.value = s;
    syncStyleModes(s);
    syncAppearanceSummary();
    try { localStorage.setItem("mdrs.style", s); } catch (e) {}
    // the phone paints its own status bar from --bg-soft
    if (typeof syncNativeChrome === "function") {
      syncNativeChrome(document.body.getAttribute("data-theme") === "dark");
    }
    if (typeof rerenderMermaidBlocks === "function") rerenderMermaidBlocks();
  }

  if (styleSelect) {
    styleSelect.addEventListener("change", function () {
      applyStylePreset(styleSelect.value);
    });
  }
  if (styleModes) {
    styleModes.addEventListener("click", function (ev) {
      var btn = ev.target.closest && ev.target.closest("button[data-style]");
      if (!btn) return;
      applyStylePreset(btn.getAttribute("data-style"));
    });
  }
  if (uiStyleModes) {
    uiStyleModes.addEventListener("click", function (ev) {
      var btn = ev.target.closest && ev.target.closest("button[data-ui-style]");
      if (!btn) return;
      applyUiStyle(btn.getAttribute("data-ui-style"));
    });
  }
  if (accentModes) {
    accentModes.addEventListener("click", function (ev) {
      var btn = ev.target.closest && ev.target.closest("button[data-accent]");
      if (!btn) return;
      applyAccent(btn.getAttribute("data-accent"));
    });
  }
  if (btnAccentAuto) {
    btnAccentAuto.addEventListener("click", function () {
      applyAccent("default");
    });
  }

  var DEFAULT_CLEAN_DIRS = ["assets", "attachment", "attachments", "images", "img", "media", "attchment"];
  var DEFAULT_CLEAN_TRASH = ".trash";
  var cleanPathInput = document.getElementById("clean-target-path");
  var cleanBrowseBtn = document.getElementById("btn-clean-browse");
  var cleanUseWsBtn = document.getElementById("btn-clean-use-ws");
  var cleanDirsListEl = document.getElementById("clean-dirs-list");
  var cleanDirInput = document.getElementById("clean-dir-input");
  var cleanDirAddBtn = document.getElementById("btn-clean-dir-add");
  var cleanTrashInput = document.getElementById("clean-trash-dir");
  var cleanPermWarnEl = document.getElementById("clean-perm-warn");
  var cleanResetBtn = document.getElementById("btn-clean-reset");
  var cleanBtn = document.getElementById("btn-clean-assets");
  var cleanDirs = DEFAULT_CLEAN_DIRS.slice();

  function validCleanDirName(raw) {
    var name = String(raw || "").trim().replace(/^[\\/]+|[\\/]+$/g, "");
    if (!name || name === "." || name === "..") return "";
    if (/[\\/:*?"<>|\x00-\x1f]/.test(name)) return "";
    return name;
  }

  function saveCleanDirs() {
    try { localStorage.setItem("mdrs.cleanDirs", JSON.stringify(cleanDirs)); } catch (e) {}
  }

  function syncCleanTrashUi() {
    var trashVal = cleanTrashInput ? cleanTrashInput.value.trim() : DEFAULT_CLEAN_TRASH;
    var isPerm = trashVal === "";
    if (cleanPermWarnEl) cleanPermWarnEl.classList.toggle("is-hidden", !isPerm);
    if (cleanBtn) {
      cleanBtn.classList.toggle("is-danger", isPerm);
      if (!cleanBtn.disabled) {
        cleanBtn.textContent = isPerm ? "扫描并永久删除无用图片" : "扫描并清理无用图片";
      }
    }
  }

  function renderCleanDirs() {
    if (!cleanDirsListEl) return;
    cleanDirsListEl.replaceChildren();
    if (!cleanDirs.length) {
      cleanDirsListEl.appendChild(el("span", "clean-dirs-empty", "当前未配置附件目录，仅直接指定图片文件夹时可扫描"));
      return;
    }
    cleanDirs.forEach(function (dirName, idx) {
      var chip = el("span", "clean-dir-chip");
      chip.appendChild(document.createTextNode(dirName));
      var del = document.createElement("button");
      del.type = "button";
      del.className = "clean-dir-del";
      del.textContent = "×";
      del.title = "移除 " + dirName;
      del.setAttribute("aria-label", "移除 " + dirName);
      del.addEventListener("click", function () {
        cleanDirs.splice(idx, 1);
        saveCleanDirs();
        renderCleanDirs();
      });
      chip.appendChild(del);
      cleanDirsListEl.appendChild(chip);
    });
  }

  function addCleanDirsFromInput() {
    if (!cleanDirInput) return;
    var raw = cleanDirInput.value.trim();
    if (!raw) return;
    var parts = raw.split(/[,\uFF0C;；]+/);
    var added = 0;
    var bad = [];
    parts.forEach(function (part) {
      var trimmed = part.trim();
      if (!trimmed) return;
      var valid = validCleanDirName(trimmed);
      if (!valid) {
        bad.push(trimmed);
        return;
      }
      var exists = cleanDirs.some(function (d) { return d.toLowerCase() === valid.toLowerCase(); });
      if (!exists) {
        cleanDirs.push(valid);
        added += 1;
      }
    });
    if (added > 0) {
      saveCleanDirs();
      renderCleanDirs();
      cleanDirInput.value = "";
      if (typeof showToast === "function") showToast("已添加 " + added + " 个附件目录");
    } else if (bad.length) {
      if (typeof showToast === "function") showToast("目录名称不能包含路径分隔符或特殊字符：" + bad.join(", "));
    } else {
      cleanDirInput.value = "";
      if (typeof showToast === "function") showToast("该目录名称已在列表中");
    }
  }

  try {
    if (cleanPathInput && !embedMode) {
      var savedCleanPath = localStorage.getItem("mdrs.cleanPath");
      if (savedCleanPath) cleanPathInput.value = savedCleanPath;
    }
    var savedCleanDirs = localStorage.getItem("mdrs.cleanDirs");
    if (savedCleanDirs !== null) {
      var parsedDirs = JSON.parse(savedCleanDirs);
      if (Array.isArray(parsedDirs)) {
        var nextDirs = [];
        parsedDirs.forEach(function (d) {
          var v = validCleanDirName(d);
          if (v && !nextDirs.some(function (x) { return x.toLowerCase() === v.toLowerCase(); })) {
            nextDirs.push(v);
          }
        });
        cleanDirs = nextDirs;
      }
    }
    var savedTrashDir = localStorage.getItem("mdrs.cleanTrashDir");
    if (cleanTrashInput) {
      cleanTrashInput.value = (savedTrashDir !== null) ? savedTrashDir : DEFAULT_CLEAN_TRASH;
    }
  } catch (e) {}

  if (cleanPathInput && !embedMode) {
    var saveCleanPath = function () {
      try { localStorage.setItem("mdrs.cleanPath", cleanPathInput.value.trim()); } catch (e) {}
    };
    cleanPathInput.addEventListener("input", saveCleanPath);
    cleanPathInput.addEventListener("change", saveCleanPath);
    if (cleanBrowseBtn) {
      cleanBrowseBtn.addEventListener("click", function () {
        var startDir = cleanPathInput.value.trim() || state.folder || "";
        pickNativeDialog("/api/dialog/open-folder", { dir: startDir }, {
          title: "选择要清理的文件夹",
          label: "文件夹路径（可以是工作区、笔记目录或附件文件夹）",
          value: startDir,
          confirmLabel: "确定"
        }).then(function (chosen) {
          if (!chosen) return;
          cleanPathInput.value = chosen;
          saveCleanPath();
        });
      });
    }
    if (cleanUseWsBtn) {
      cleanUseWsBtn.addEventListener("click", function () {
        if (!state.folder) {
          if (typeof showToast === "function") showToast("当前未打开工作区");
          return;
        }
        cleanPathInput.value = state.folder;
        saveCleanPath();
      });
    }
  }
  if (cleanDirAddBtn) cleanDirAddBtn.addEventListener("click", addCleanDirsFromInput);
  if (cleanDirInput) {
    cleanDirInput.addEventListener("keydown", function (ev) {
      if (ev.key === "Enter") {
        ev.preventDefault();
        addCleanDirsFromInput();
      }
    });
  }
  if (cleanTrashInput) {
    var saveTrashDir = function () {
      try { localStorage.setItem("mdrs.cleanTrashDir", cleanTrashInput.value.trim()); } catch (e) {}
      syncCleanTrashUi();
    };
    cleanTrashInput.addEventListener("input", saveTrashDir);
    cleanTrashInput.addEventListener("change", saveTrashDir);
  }
  if (cleanResetBtn) {
    cleanResetBtn.addEventListener("click", function () {
      if (cleanPathInput) cleanPathInput.value = "";
      if (cleanDirInput) cleanDirInput.value = "";
      cleanDirs = DEFAULT_CLEAN_DIRS.slice();
      if (cleanTrashInput) cleanTrashInput.value = DEFAULT_CLEAN_TRASH;
      try {
        localStorage.removeItem("mdrs.cleanPath");
        localStorage.removeItem("mdrs.cleanDirs");
        localStorage.removeItem("mdrs.cleanTrashDir");
      } catch (e) {}
      renderCleanDirs();
      syncCleanTrashUi();
      var resEl = document.getElementById("clean-result");
      if (resEl) {
        resEl.textContent = "";
        resEl.className = "clean-result is-hidden";
      }
      if (typeof showToast === "function") showToast("已恢复附件清理默认设置");
    });
  }
  renderCleanDirs();
  syncCleanTrashUi();

  if (cleanBtn) {
    cleanBtn.addEventListener("click", function () {
      if (cleanBtn.disabled) return;
      var customPath = (!embedMode && cleanPathInput) ? cleanPathInput.value.trim() : "";
      var trashVal = cleanTrashInput ? cleanTrashInput.value.trim() : DEFAULT_CLEAN_TRASH;
      var isPerm = trashVal === "";
      var runClean = function () {
        cleanBtn.disabled = true;
        cleanBtn.textContent = "正在扫描…";
        var resEl = document.getElementById("clean-result");
        if (resEl) {
          resEl.textContent = "正在扫描无用图片…";
          resEl.className = "clean-result";
        }
        var payload = {
          path: customPath,
          notesRoot: state.folder || "",
          attachmentDirs: cleanDirs.slice(),
          trashDir: trashVal,
          permanentDelete: isPerm
        };
        api("/api/assets/clean", payload, { timeout: 20000 }).then(function (r) {
          cleanBtn.disabled = false;
          syncCleanTrashUi();
          if (!resEl) return;
          if (!r || r.error) {
            resEl.textContent = "清理失败：" + ((r && r.error) || "未知错误");
            resEl.className = "clean-result is-error";
          } else if (!r.removed || !r.removed.length) {
            var scopeHint = (r.scannedDirs && r.scannedDirs.length)
              ? ("已检查 " + r.scannedDirs.length + " 个附件目录")
              : ("目录 " + (r.targetPath || customPath || state.folder || "当前目录") + " 中未发现匹配的附件子目录或图片");
            resEl.textContent = "检查完毕（" + scopeHint + "）：未发现未被引用的图片。";
            resEl.className = "clean-result is-ok";
          } else {
            if (r.permanentlyDeleted) {
              resEl.textContent = "已永久删除 " + r.removed.length + " 张无用图片：" + r.removed.join(", ");
            } else {
              resEl.textContent = "已将 " + r.removed.length + " 张无用图片移入 " + (r.trashDir || DEFAULT_CLEAN_TRASH) + "/：" + r.removed.join(", ");
            }
            resEl.className = "clean-result is-ok";
            if (state.folder) {
              state.treeCache = {};
              refreshFolder(state.folder);
            }
          }
        }).catch(function () {
          cleanBtn.disabled = false;
          syncCleanTrashUi();
          if (resEl) {
            resEl.textContent = "清理失败：请求异常";
            resEl.className = "clean-result is-error";
          }
        });
      };
      if (isPerm) {
        showConfirmDialog({
          title: "永久删除未引用图片",
          body: "当前未设置回收目录，扫描到的未引用孤立图片将被永久删除且无法恢复！确认继续吗？",
          confirmLabel: "确认永久删除",
          danger: true
        }).then(function (ok) { if (ok) runClean(); });
        return;
      }
      runClean();
    });
  }

  function setZoom(px) {
    currentZoom = Math.max(11.9, Math.min(27.2, Math.round(px * 100) / 100));
    applyEffectiveFontSize();
    try { localStorage.setItem("mdrs.zoom", String(currentZoom)); } catch (e) {}
  }
  var focusBtn = document.getElementById("btn-focus");
  if (focusBtn) focusBtn.addEventListener("click", toggleFocusMode);
  var roBtn = document.getElementById("btn-readonly");
  if (roBtn) roBtn.addEventListener("click", toggleReadonly);
  var zOutBtn = document.getElementById("btn-zoom-out");
  if (zOutBtn) zOutBtn.addEventListener("click", function () { setZoom(currentZoom - 1.7); });
  var zInBtn = document.getElementById("btn-zoom-in");
  if (zInBtn) zInBtn.addEventListener("click", function () { setZoom(currentZoom + 1.7); });
  var zResetBtn = document.getElementById("btn-zoom-reset");
  if (zResetBtn) zResetBtn.addEventListener("click", function () { applyReadScale(1); setZoom(17); });

  document.addEventListener("keydown", function (ev) {
    // the titles on those two buttons promise these keys
    if (ev.key === "F9") { ev.preventDefault(); toggleReadonly(); return; }
    if (ev.key === "F8") { ev.preventDefault(); toggleFocusMode(); return; }
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey) {
      if (ev.key === "=" || ev.key === "+") {
        ev.preventDefault();
        setZoom(currentZoom + 1.7);
      } else if (ev.key === "-") {
        ev.preventDefault();
        setZoom(currentZoom - 1.7);
      }
    }
  });
  var darkMql = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;

  /// Android WebView does not necessarily report prefers-color-scheme, so the
  /// shell is asked directly when it is available.
  function systemPrefersDark() {
    if (nativeBridge && nativeBridge.systemDark) {
      try { return !!nativeBridge.systemDark(); } catch (e) {}
    }
    return !!(darkMql && darkMql.matches);
  }

  window.__mdrsThemeChanged = function () {
    applyThemeMode(themeMode);
  };

  function applyThemeMode(mode) {
    if (mode !== "light" && mode !== "dark" && mode !== "system") mode = "system";
    themeMode = mode;
    var isDark = mode === "dark" || (mode === "system" && systemPrefersDark());
    document.body.setAttribute("data-theme", isDark ? "dark" : "light");
    try { localStorage.setItem("mdrs.theme", mode); } catch (e) {}
    if (typeof syncThemeModes === "function") syncThemeModes();
    if (typeof syncAppearanceSummary === "function") syncAppearanceSummary();
    syncNativeChrome(isDark);
    if (typeof rerenderMermaidBlocks === "function") rerenderMermaidBlocks();
  }

  /// The Android shell paints the system status bar itself; without this it
  /// stayed at the *system* theme and cut a light strip across a dark page.
  function rgbToHex(c) {
    var m = /rgba?\(\s*(\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?\s*\)/.exec(c || "");
    if (!m) return "";
    if (m[4] !== undefined && parseFloat(m[4]) === 0) return "";
    var hex = "#";
    for (var i = 1; i <= 3; i++) {
      var v = parseInt(m[i], 10).toString(16);
      hex += v.length === 1 ? "0" + v : v;
    }
    return hex;
  }

  function resolveColorHex(c) {
    var s = String(c || "").trim();
    if (!s) return "";
    if (/^#[0-9a-f]{6}$/i.test(s)) return s.toLowerCase();
    if (/^#[0-9a-f]{3}$/i.test(s)) {
      return ("#" + s[1] + s[1] + s[2] + s[2] + s[3] + s[3]).toLowerCase();
    }
    return rgbToHex(s);
  }

  function pageColorHex() {
    var bodyStyle = getComputedStyle(document.body);
    return resolveColorHex(bodyStyle.backgroundColor)
      || resolveColorHex(bodyStyle.getPropertyValue("--bg"))
      || resolveColorHex(getComputedStyle(document.documentElement).getPropertyValue("--bg"))
      || "";
  }

  function barColorHex() {
    var bar = document.getElementById("bar");
    var raw = bar ? getComputedStyle(bar).backgroundColor : "";
    var hex = resolveColorHex(raw);
    if (hex) return hex;
    var soft = getComputedStyle(document.documentElement).getPropertyValue("--bg-soft").trim()
      || getComputedStyle(document.body).getPropertyValue("--bg-soft").trim();
    hex = resolveColorHex(soft);
    if (hex) return hex;
    return pageColorHex();
  }

  function desktopChromeColors() {
    var rootStyle = getComputedStyle(document.documentElement);
    var bodyStyle = getComputedStyle(document.body);
    var bar = document.getElementById("bar");
    var side = document.getElementById("sidebar");

    var caption = (bar && resolveColorHex(getComputedStyle(bar).backgroundColor))
      || (side && resolveColorHex(getComputedStyle(side).backgroundColor))
      || resolveColorHex(bodyStyle.getPropertyValue("--bg-soft"))
      || resolveColorHex(rootStyle.getPropertyValue("--bg-soft"))
      || resolveColorHex(bodyStyle.backgroundColor);

    var text = resolveColorHex(bodyStyle.color)
      || resolveColorHex(bodyStyle.getPropertyValue("--fg"))
      || resolveColorHex(rootStyle.getPropertyValue("--fg"));

    var border = (bar && resolveColorHex(getComputedStyle(bar).borderBottomColor))
      || resolveColorHex(bodyStyle.getPropertyValue("--line"))
      || resolveColorHex(rootStyle.getPropertyValue("--line"))
      || caption;

    return { caption: caption, text: text, border: border, bg: pageColorHex() || caption };
  }

  var chromeSyncRaf = 0;

  function syncNativeChrome(isDark) {
    if (nativeBridge && nativeBridge.setTheme) {
      var barHex = barColorHex();
      var pageHex = pageColorHex() || barHex;
      try {
        if (nativeBridge.setThemePalette) {
          nativeBridge.setThemePalette(!!isDark, barHex, pageHex);
        } else {
          nativeBridge.setTheme(!!isDark, barHex);
        }
      } catch (e) {}
    }
    if (desktopApp && window.ipc && typeof window.ipc.postMessage === "function") {
      var sendChrome = function () {
        var colors = desktopChromeColors();
        try {
          window.ipc.postMessage(JSON.stringify({
            type: "chrome",
            dark: !!isDark,
            caption: colors.caption,
            text: colors.text,
            border: colors.border,
            bg: colors.bg
          }));
        } catch (e) {}
      };
      if (typeof requestAnimationFrame === "function") {
        if (chromeSyncRaf) cancelAnimationFrame(chromeSyncRaf);
        chromeSyncRaf = requestAnimationFrame(function () {
          chromeSyncRaf = 0;
          sendChrome();
        });
      } else {
        sendChrome();
      }
    }
  }

  window.__dianmoBeforeClose = function () {
    var postIpc = function (type) {
      if (window.ipc && typeof window.ipc.postMessage === "function") {
        try { window.ipc.postMessage(JSON.stringify({ type: type })); } catch (e) {}
      }
    };
    var approve = function () { postIpc("close-approved"); };
    var cancel = function () { postIpc("close-cancelled"); };
    if (!state.meta || !state.meta.dirty) {
      approve();
      return;
    }
    if (state.autosave && state.meta.path) {
      api("/api/save", { path: state.meta.path }).then(function (r) {
        if (!r || !r.error) { approve(); return; }
        showConfirmDialog({
          title: "有未保存的修改",
          body: "自动保存失败（" + r.error + "），确定直接退出吗？",
          confirmLabel: "不保存并退出",
          danger: true
        }).then(function (ok) { if (ok) approve(); else cancel(); });
      });
      return;
    }
    showConfirmDialog({
      title: "有未保存的修改",
      body: "当前笔记还有未保存的修改，确定直接退出吗？",
      confirmLabel: "不保存并退出",
      danger: true
    }).then(function (ok) { if (ok) approve(); else cancel(); });
  };

  if (darkMql && darkMql.addEventListener) {
    darkMql.addEventListener("change", function () {
      if (themeMode === "system") applyThemeMode("system");
    });
  }

  document.addEventListener("keydown", function (ev) {
    if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === "l") {
      ev.preventDefault();
      toggleSidebar();
    }
  });

  // The unload guard would block automated UI checks; it stays off for ?e2e=1.
  if (window.location.search.indexOf("e2e") < 0) {
    window.addEventListener("beforeunload", function (ev) {
      if (state.meta && state.meta.dirty) {
        ev.preventDefault();
        ev.returnValue = "";
      }
    });
  }

  // ----- boot -----

  fetch("/api/boot").then(function (r) { return r.json(); }).then(function (r) {
    if (typeof r.text === "string") setDocLinesFromText(r.text);
    state.view = r.view;
    state.meta = r.state;
    if (r.token) state.token = r.token;
    if (r.version) state.version = r.version;
    applyPrefs(r.prefs);
    if (r.pins) state.pins = r.pins;
    if (r.keymap) {
      state.keymap = r.keymap;
      rebuildKeyIndex();
    }
    try {
      state.folder = localStorage.getItem("mdrs.folder") || "";
      state.focus = localStorage.getItem("mdrs.focus") === "1";
      state.readonly = localStorage.getItem("mdrs.readonly") === "1";
      setAutoSaveUi(localStorage.getItem("mdrs.autosave") !== "0");
      applyStylePreset(localStorage.getItem("mdrs.style") || DEFAULT_STYLE);
      applyUiStyle(localStorage.getItem("mdrs.uiStyle") || DEFAULT_UI_STYLE);
      applyAccent(localStorage.getItem("mdrs.accent") || DEFAULT_ACCENT);
      applyThemeMode(localStorage.getItem("mdrs.theme") || "system");
      var savedZoom = parseFloat(localStorage.getItem("mdrs.zoom"));
      if (!isNaN(savedZoom)) setZoom(savedZoom);
    } catch (e) {}
    setModeClass("focus-mode", state.focus);
    applyReadonly();
    syncModeButtons();
    if (nativeBridge && nativeBridge.treeRoot) {
      var grantedRoot = nativeBridge.treeRoot();
      if (grantedRoot) state.folder = grantedRoot;
    } else if (!embedMode) {
      try {
        var qsFolder = new URLSearchParams(window.location.search).get("folder");
        if (qsFolder) {
          state.folder = qsFolder;
          rememberFolder(qsFolder);
        }
      } catch (e) {}
    }
    if (state.folder) {
      state.expanded[state.folder] = true;
      loadDir(state.folder).then(function () {
        // On the phone the picked tree is already open: expand down to the
        // document. On the desktop the panel opens where it was left and only
        // follows a file when one is opened (revealCurrentFile).
        if (embedMode) expandToCurrent(); else renderTree();
      });
    }
    paint(r.view);
    paintMeta(r.view, r.state);
    if (r.tabs) renderTabs(r.tabs);
    // Crash recovery matters on the phone too: the WebView is killed silently
    // when Android needs the memory. The engine only reports a draft that
    // differs from the current text, so showing it can never hide real content.
    if (r.draft) showDraftBanner(r.draft);
    loadRecent();
    setSourceUi(r.source);
    setCaret(0, 0);
    write.focus();
    if (!r.source) jumpTo(0, 0);
    if (!embedMode && window.location.search.indexOf("e2e") < 0 && autoUpdateEnabled) {
      try {
        var lastChk = Number(localStorage.getItem("mdrs.lastUpdateCheck") || "0");
        if (Date.now() - lastChk > 24 * 60 * 60 * 1000) {
          localStorage.setItem("mdrs.lastUpdateCheck", String(Date.now()));
          api("/api/update", {}, { timeout: 15000 }).then(function (u) {
            if (u && u.hasUpdate) renderUpdate(u);
          }).catch(function () {});
        }
      } catch (e) {}
    }
  });

  // Prevent browser pinch-zoom across mobile WebView while preserving scroll/tap.
  document.addEventListener("touchmove", function (ev) {
    if (ev.touches && ev.touches.length > 1) {
      ev.preventDefault();
    }
  }, { passive: false });
  document.addEventListener("gesturestart", function (ev) {
    ev.preventDefault();
  });
})();