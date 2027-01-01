/* Goliath Download Manager — website interactions */
(() => {
  "use strict";

  const REPO = "harrykaripidis/goliath-download-manager";
  const RELEASES_API = `https://api.github.com/repos/${REPO}/releases/latest`;
  const RELEASES_PAGE = `https://github.com/${REPO}/releases`;
  const FALLBACK = {
    tag: "v1.2.1",
    publishedAt: "2026-12-31T21:22:43Z",
    htmlUrl: `${RELEASES_PAGE}/tag/v1.2.1`,
    assets: {
      installer: {
        name: "GoliathDownloadManager-1.2.1-Setup-x64.exe",
        size: 3660751,
        url: `https://github.com/${REPO}/releases/download/v1.2.1/GoliathDownloadManager-1.2.1-Setup-x64.exe`,
      },
      portable: {
        name: "GoliathDownloadManager-1.2.1-portable-x64.zip",
        size: 4468050,
        url: `https://github.com/${REPO}/releases/download/v1.2.1/GoliathDownloadManager-1.2.1-portable-x64.zip`,
      },
      chrome: {
        name: "goliath-chrome-1.2.1.zip",
        size: 60033,
        url: `https://github.com/${REPO}/releases/download/v1.2.1/goliath-chrome-1.2.1.zip`,
      },
      firefox: {
        name: "goliath-firefox-1.2.1.xpi",
        size: 59748,
        url: `https://github.com/${REPO}/releases/download/v1.2.1/goliath-firefox-1.2.1.xpi`,
      },
    },
  };

  const $ = (selector, scope = document) => scope.querySelector(selector);
  const $$ = (selector, scope = document) => Array.from(scope.querySelectorAll(selector));
  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const finePointer = window.matchMedia("(hover: hover) and (pointer: fine)");

  const formatBytes = (bytes) => {
    if (!Number.isFinite(bytes) || bytes <= 0) return "";
    if (bytes < 1024) return `${bytes} B`;
    const units = ["KB", "MB", "GB"];
    let value = bytes / 1024;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit += 1;
    }
    const digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
    return `${value.toFixed(digits).replace(/\.0+$/, "")} ${units[unit]}`;
  };

  const formatDate = (iso) => {
    if (!iso) return "";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
  };

  /* ── Latest release / download links ─────────────────────────────────── */
  const pickAsset = (assets, kind) => {
    const list = Array.isArray(assets) ? assets : [];
    const matchers = {
      installer: (name) => /setup.*\.exe$/i.test(name) && !/portable/i.test(name),
      portable: (name) => /portable.*\.zip$/i.test(name),
      chrome: (name) => /chrome.*\.zip$/i.test(name),
      firefox: (name) => /firefox.*\.xpi$/i.test(name),
    };
    const match = matchers[kind];
    const asset = match ? list.find((item) => match(item.name || "")) : null;
    if (!asset) return null;
    return {
      name: asset.name,
      size: Number(asset.size) || 0,
      url: asset.browser_download_url,
    };
  };

  const releaseData = {
    tag: FALLBACK.tag,
    publishedAt: FALLBACK.publishedAt,
    htmlUrl: FALLBACK.htmlUrl,
    assets: { ...FALLBACK.assets },
    live: false,
  };

  const applyRelease = (release, live) => {
    const rawTag = release?.tag_name || release?.tag;
    if (!rawTag) return;
    const tag = String(rawTag);
    releaseData.tag = tag;
    releaseData.publishedAt = release.published_at || release.publishedAt || "";
    releaseData.htmlUrl = release.html_url || release.htmlUrl || RELEASES_PAGE;
    releaseData.live = Boolean(live);

    const assets = release.assets || [];
    let foundAny = false;
    for (const kind of Object.keys(FALLBACK.assets)) {
      const picked = pickAsset(assets, kind);
      if (picked) {
        releaseData.assets[kind] = picked;
        foundAny = true;
      } else if (!live) {
        releaseData.assets[kind] = FALLBACK.assets[kind];
      }
    }
    if (live && !foundAny) return;

    $$(".js-version").forEach((el) => {
      el.textContent = tag.startsWith("v") ? tag : `v${tag}`;
    });
    $$(".js-release-date").forEach((el) => {
      el.textContent = formatDate(releaseData.publishedAt);
    });

    $$(".js-asset").forEach((el) => {
      const kind = el.dataset.asset;
      const asset = releaseData.assets[kind];
      if (!asset) return;
      el.setAttribute("href", asset.url);
      el.setAttribute("download", "");
      el.setAttribute("rel", "noopener");
    });

    $$(".js-asset-size").forEach((el) => {
      const kind = el.dataset.sizeFor;
      const asset = releaseData.assets[kind];
      el.textContent = asset ? formatBytes(asset.size) : "";
    });

    $$(".js-asset-name").forEach((el) => {
      const kind = el.dataset.nameFor;
      const asset = releaseData.assets[kind];
      el.textContent = asset ? asset.name : "";
    });

    const versionBadge = `Latest ${releaseData.tag}${releaseData.live ? " · fetched from GitHub" : ""}`;
    $$("[data-release-state]").forEach((el) => {
      el.textContent = versionBadge;
      el.classList.toggle("is-ok", releaseData.live);
      el.classList.remove("is-error");
    });
  };

  const loadLatestRelease = async () => {
    try {
      const response = await fetch(RELEASES_API, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!response.ok) throw new Error(`GitHub API responded ${response.status}`);
      const release = await response.json();
      if (!release || release.draft || release.prerelease) {
        throw new Error("No published stable release returned");
      }
      applyRelease(release, true);
    } catch (error) {
      console.error("[Goliath site] Could not refresh release info; using bundled links.", error);
      applyRelease(FALLBACK, false);
    }
  };

  /* ── Website style: Default / Minimalistic ───────────────────────────── */
  const SITE_STYLE_KEY = "goliath.site.style";
  const SITE_THEME_COLORS = { default: "#05070e", minimalistic: "#111214" };

  const applySiteStyle = (style, persist = false) => {
    const normalized = style === "minimalistic" ? "minimalistic" : "default";
    const root = document.documentElement;
    root.dataset.style = normalized;

    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", SITE_THEME_COLORS[normalized]);

    $$("[data-shot-default]").forEach((image) => {
      const next = normalized === "minimalistic" ? image.dataset.shotMinimal : image.dataset.shotDefault;
      if (next && image.getAttribute("src") !== next) image.setAttribute("src", next);
    });

    $$(".site-theme-btn").forEach((button) => {
      const active = button.dataset.siteStyle === normalized;
      button.classList.toggle("is-active", active);
      button.setAttribute("aria-pressed", String(active));
    });

    if (persist) {
      try {
        localStorage.setItem(SITE_STYLE_KEY, normalized);
      } catch (error) {
        /* storage can be unavailable in private mode */
      }
    }

    document.dispatchEvent(new CustomEvent("goliath:site-style", { detail: normalized }));
  };

  const initSiteStyle = () => {
    let saved = "default";
    try {
      saved = localStorage.getItem(SITE_STYLE_KEY) === "minimalistic" ? "minimalistic" : "default";
    } catch (error) {
      saved = "default";
    }
    applySiteStyle(saved, false);
    $$(".site-theme-btn").forEach((button) => {
      button.addEventListener("click", () => applySiteStyle(button.dataset.siteStyle, true));
    });
  };

  /* ── Dropdowns ───────────────────────────────────────────────────────── */
  const dropdowns = $$("[data-dropdown]");

  const closeDropdown = (dropdown) => {
    if (!dropdown) return;
    dropdown.classList.remove("is-open");
    const toggle = $(".dropdown-toggle", dropdown);
    if (toggle) toggle.setAttribute("aria-expanded", "false");
  };

  const closeAllDropdowns = (except) => {
    dropdowns.forEach((dropdown) => {
      if (dropdown !== except) closeDropdown(dropdown);
    });
  };

  dropdowns.forEach((dropdown) => {
    const toggle = $(".dropdown-toggle", dropdown);
    const menu = $(".dropdown-menu", dropdown);
    if (!toggle || !menu) return;

    toggle.addEventListener("click", (event) => {
      event.stopPropagation();
      const willOpen = !dropdown.classList.contains("is-open");
      closeAllDropdowns(dropdown);
      dropdown.classList.toggle("is-open", willOpen);
      toggle.setAttribute("aria-expanded", String(willOpen));
      if (willOpen) {
        const first = $(".dropdown-item", menu);
        if (first && event.detail === 0) first.focus({ preventScroll: true });
      }
    });

    dropdown.addEventListener("keydown", (event) => {
      const isOpen = dropdown.classList.contains("is-open");
      if (event.key === "Escape") {
        if (isOpen) {
          closeDropdown(dropdown);
          toggle.focus();
        }
        return;
      }
      if (!isOpen) return;

      const items = $$(".dropdown-item", menu);
      const index = items.indexOf(document.activeElement);

      if (event.key === "ArrowDown") {
        event.preventDefault();
        const next = items[(index + 1) % items.length];
        next?.focus();
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        const prev = items[(index - 1 + items.length) % items.length];
        prev?.focus();
      } else if (event.key === "Home") {
        event.preventDefault();
        items[0]?.focus();
      } else if (event.key === "End") {
        event.preventDefault();
        items[items.length - 1]?.focus();
      } else if (event.key === "Tab") {
        closeDropdown(dropdown);
      }
    });

    menu.addEventListener("click", (event) => {
      if (event.target.closest(".dropdown-item")) closeDropdown(dropdown);
    });
  });

  document.addEventListener("click", (event) => {
    if (!event.target.closest("[data-dropdown]")) closeAllDropdowns();
  });

  /* ── Mobile navigation ───────────────────────────────────────────────── */
  const header = $("#siteHeader");
  const navLinks = $("#navLinks");
  const menuToggle = $("#menuToggle");

  const closeMobileMenu = () => {
    if (!navLinks || !menuToggle) return;
    navLinks.classList.remove("is-open");
    menuToggle.setAttribute("aria-expanded", "false");
    menuToggle.setAttribute("aria-label", "Open menu");
  };

  menuToggle?.addEventListener("click", (event) => {
    event.stopPropagation();
    const open = !navLinks.classList.contains("is-open");
    navLinks.classList.toggle("is-open", open);
    menuToggle.setAttribute("aria-expanded", String(open));
    menuToggle.setAttribute("aria-label", open ? "Close menu" : "Open menu");
    if (open) closeAllDropdowns();
  });

  navLinks?.addEventListener("click", (event) => {
    if (event.target.closest("a")) closeMobileMenu();
  });

  document.addEventListener("click", (event) => {
    if (!event.target.closest("#navLinks") && !event.target.closest("#menuToggle")) closeMobileMenu();
  });

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      closeAllDropdowns();
      closeMobileMenu();
    }
  });

  /* ── Header, scroll progress, back-to-top, active nav ────────────────── */
  const progressBar = $("#scrollProgress");
  const toTop = $("#toTop");
  const navAnchors = $$(".nav-links a[href^='#']");
  const trackedSections = navAnchors
    .map((link) => $(link.getAttribute("href")))
    .filter(Boolean);

  let scrollTicking = false;
  const updateScrollUi = () => {
    const scrollTop = window.scrollY || document.documentElement.scrollTop;
    const maxScroll = Math.max(1, document.documentElement.scrollHeight - window.innerHeight);
    const ratio = Math.min(1, Math.max(0, scrollTop / maxScroll));

    if (progressBar) progressBar.style.width = `${(ratio * 100).toFixed(2)}%`;
    header?.classList.toggle("is-scrolled", scrollTop > 18);
    toTop?.classList.toggle("is-visible", scrollTop > 560);

    const probe = scrollTop + window.innerHeight * 0.34;
    let currentId = "";
    for (const section of trackedSections) {
      if (section.offsetTop <= probe) currentId = section.id;
    }
    if (window.innerHeight + scrollTop >= document.documentElement.scrollHeight - 4) {
      currentId = trackedSections[trackedSections.length - 1]?.id || currentId;
    }
    if (scrollTop < 120) currentId = "";
    navAnchors.forEach((link) => {
      const isActive = link.getAttribute("href") === `#${currentId}`;
      link.classList.toggle("is-active", isActive);
      if (isActive) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    });

    scrollTicking = false;
  };

  window.addEventListener(
    "scroll",
    () => {
      if (!scrollTicking) {
        scrollTicking = true;
        window.requestAnimationFrame(updateScrollUi);
      }
    },
    { passive: true },
  );
  window.addEventListener("resize", updateScrollUi, { passive: true });
  updateScrollUi();

  toTop?.addEventListener("click", () => {
    window.scrollTo({ top: 0, behavior: reducedMotion.matches ? "auto" : "smooth" });
  });

  /* ── Reveal on scroll ────────────────────────────────────────────────── */
  const revealTargets = $$(".reveal");
  if ("IntersectionObserver" in window && !reducedMotion.matches) {
    const revealObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            entry.target.classList.add("is-visible");
            revealObserver.unobserve(entry.target);
          }
        }
      },
      { threshold: 0.14, rootMargin: "0px 0px -7% 0px" },
    );
    revealTargets.forEach((target) => revealObserver.observe(target));
  } else {
    revealTargets.forEach((target) => target.classList.add("is-visible"));
  }

  /* ── Animated stat counters ──────────────────────────────────────────── */
  const counters = $$("[data-count]");
  const runCounter = (el) => {
    const target = Number(el.dataset.count) || 0;
    if (reducedMotion.matches || target === 0) {
      el.textContent = String(target);
      return;
    }
    const duration = 1200;
    const start = performance.now();
    const easeOut = (t) => 1 - Math.pow(1 - t, 3);
    const tick = (now) => {
      const progress = Math.min(1, (now - start) / duration);
      el.textContent = String(Math.round(target * easeOut(progress)));
      if (progress < 1) window.requestAnimationFrame(tick);
    };
    window.requestAnimationFrame(tick);
  };

  if ("IntersectionObserver" in window) {
    const counterObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            runCounter(entry.target);
            counterObserver.unobserve(entry.target);
          }
        }
      },
      { threshold: 0.5 },
    );
    counters.forEach((counter) => counterObserver.observe(counter));
  }

  /* ── Screenshot lightbox ─────────────────────────────────────────────── */
  const lightbox = $("#lightbox");
  const lightboxImg = $("#lightboxImg");
  const lightboxCaption = $("#lightboxCaption");
  const lightboxClose = $("#lightboxClose");
  let lastFocusedElement = null;

  const closeLightbox = () => {
    if (!lightbox || lightbox.hidden) return;
    lightbox.classList.remove("is-open");
    document.body.style.overflow = "";
    window.setTimeout(() => {
      if (lightbox) lightbox.hidden = true;
    }, 180);
    lastFocusedElement?.focus?.({ preventScroll: true });
  };

  if (lightbox && lightboxImg && lightboxClose) {
    $$("img[data-lightbox]").forEach((image) => {
      image.setAttribute("tabindex", "0");
      image.setAttribute("role", "button");
      image.setAttribute("aria-label", `Open larger preview: ${image.alt || "Goliath screenshot"}`);

      const openLightbox = () => {
        lastFocusedElement = image;
        lightboxImg.src = image.currentSrc || image.src;
        lightboxImg.alt = image.alt || "";
        if (lightboxCaption) lightboxCaption.textContent = image.dataset.caption || image.alt || "";
        lightbox.hidden = false;
        document.body.style.overflow = "hidden";
        window.requestAnimationFrame(() => lightbox.classList.add("is-open"));
        lightboxClose.focus({ preventScroll: true });
      };

      image.addEventListener("click", openLightbox);
      image.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          openLightbox();
        }
      });
    });

    lightboxClose.addEventListener("click", closeLightbox);
    lightbox.addEventListener("click", (event) => {
      if (event.target === lightbox) closeLightbox();
    });
    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && !lightbox.hidden) {
        event.stopPropagation();
        closeLightbox();
      }
    });
  }

  /* ── FAQ accordion (one open at a time) ──────────────────────────────── */
  const faqItems = $$(".faq-item");
  faqItems.forEach((item) => {
    item.addEventListener("toggle", () => {
      if (!item.open) return;
      faqItems.forEach((other) => {
        if (other !== item) other.open = false;
      });
    });
  });

  /* ── 3D tilt on screenshot frames ────────────────────────────────────── */
  if (finePointer.matches && !reducedMotion.matches) {
    $$("[data-tilt]").forEach((frame) => {
      const hero = frame.classList.contains("hero-shot");
      const maxTilt = hero ? 4 : 5.5;

      frame.addEventListener("pointermove", (event) => {
        if (event.pointerType === "touch") return;
        if (document.documentElement.dataset.style === "minimalistic") return;
        const rect = frame.getBoundingClientRect();
        const px = (event.clientX - rect.left) / rect.width - 0.5;
        const py = (event.clientY - rect.top) / rect.height - 0.5;
        const baseY = hero ? -4 : 0;
        frame.style.transition = "transform 0.12s ease-out, box-shadow 0.35s ease";
        frame.style.transform = `perspective(1200px) rotateY(${(px * maxTilt * 2 + baseY).toFixed(2)}deg) rotateX(${(-py * maxTilt).toFixed(2)}deg) translateY(-3px) scale(1.006)`;
      });

      frame.addEventListener("pointerleave", () => {
        frame.style.transition = "";
        frame.style.transform = "";
      });
    });
  }

  /* ── Hero network canvas ─────────────────────────────────────────────── */
  const canvas = $("#heroCanvas");
  if (canvas && canvas.getContext) {
    const ctx = canvas.getContext("2d");
    const hero = canvas.closest(".hero") || canvas.parentElement;
    const pointer = { x: -9999, y: -9999, active: false };
    let width = 0;
    let height = 0;
    let dpr = 1;
    let nodes = [];
    let rafId = 0;
    let visible = true;

    const createNodes = () => {
      const area = width * height;
      const count = Math.max(22, Math.min(64, Math.round(area / 26000)));
      nodes = Array.from({ length: count }, () => ({
        x: Math.random() * width,
        y: Math.random() * height,
        vx: (Math.random() - 0.5) * 0.24,
        vy: (Math.random() - 0.5) * 0.24,
        r: 0.8 + Math.random() * 1.6,
        hue: Math.random() > 0.55 ? "79, 124, 255" : Math.random() > 0.5 ? "34, 211, 238" : "139, 92, 246",
      }));
    };

    const resizeCanvas = () => {
      const rect = hero.getBoundingClientRect();
      width = Math.max(1, Math.round(rect.width));
      height = Math.max(1, Math.round(rect.height));
      dpr = Math.min(2, window.devicePixelRatio || 1);
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      if (nodes.length === 0) createNodes();
      else {
        for (const node of nodes) {
          node.x = Math.min(node.x, width);
          node.y = Math.min(node.y, height);
        }
      }
    };

    const draw = () => {
      if (!visible || reducedMotion.matches && !rafId) {
        // still draw one static frame below
      }
      ctx.clearRect(0, 0, width, height);
      const linkDistance = 138;

      for (const node of nodes) {
        if (!reducedMotion.matches && visible) {
          node.x += node.vx;
          node.y += node.vy;

          if (pointer.active) {
            const dx = node.x - pointer.x;
            const dy = node.y - pointer.y;
            const dist = Math.hypot(dx, dy);
            if (dist < 120 && dist > 0.01) {
              const push = ((120 - dist) / 120) * 0.45;
              node.x += (dx / dist) * push;
              node.y += (dy / dist) * push;
            }
          }

          if (node.x <= -12) node.x = width + 12;
          if (node.x >= width + 12) node.x = -12;
          if (node.y <= -12) node.y = height + 12;
          if (node.y >= height + 12) node.y = -12;
        }
      }

      for (let i = 0; i < nodes.length; i += 1) {
        for (let j = i + 1; j < nodes.length; j += 1) {
          const a = nodes[i];
          const b = nodes[j];
          const dx = a.x - b.x;
          const dy = a.y - b.y;
          const dist = Math.hypot(dx, dy);
          if (dist < linkDistance) {
            const alpha = (1 - dist / linkDistance) * 0.22;
            ctx.strokeStyle = `rgba(${a.hue}, ${alpha.toFixed(3)})`;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(a.x, a.y);
            ctx.lineTo(b.x, b.y);
            ctx.stroke();
          }
        }
      }

      for (const node of nodes) {
        ctx.fillStyle = `rgba(${node.hue}, 0.6)`;
        ctx.beginPath();
        ctx.arc(node.x, node.y, node.r, 0, Math.PI * 2);
        ctx.fill();

        if (pointer.active) {
          const dx = node.x - pointer.x;
          const dy = node.y - pointer.y;
          const dist = Math.hypot(dx, dy);
          if (dist < 190) {
            const alpha = (1 - dist / 190) * 0.4;
            ctx.strokeStyle = `rgba(34, 211, 238, ${alpha.toFixed(3)})`;
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(node.x, node.y);
            ctx.lineTo(pointer.x, pointer.y);
            ctx.stroke();
          }
        }
      }
    };

    const isMinimalistic = () => document.documentElement.dataset.style === "minimalistic";

    const loop = () => {
      if (isMinimalistic()) {
        rafId = 0;
        return;
      }
      draw();
      if (!reducedMotion.matches && visible) rafId = window.requestAnimationFrame(loop);
      else rafId = 0;
    };

    const start = () => {
      if (isMinimalistic()) {
        stop();
        return;
      }
      resizeCanvas();
      if (!rafId) {
        if (reducedMotion.matches) draw();
        else rafId = window.requestAnimationFrame(loop);
      }
    };

    const stop = () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      rafId = 0;
    };

    resizeCanvas();
    if (isMinimalistic()) {
      /* hidden by the minimalistic site style */
    } else if (reducedMotion.matches) draw();
    else rafId = window.requestAnimationFrame(loop);

    document.addEventListener("goliath:site-style", () => {
      if (isMinimalistic()) stop();
      else if (visible) start();
    });

    window.addEventListener("resize", () => {
      resizeCanvas();
      if (reducedMotion.matches) draw();
    });

    hero.addEventListener(
      "pointermove",
      (event) => {
        const rect = hero.getBoundingClientRect();
        pointer.x = event.clientX - rect.left;
        pointer.y = event.clientY - rect.top;
        pointer.active = true;
      },
      { passive: true },
    );
    hero.addEventListener(
      "pointerleave",
      () => {
        pointer.active = false;
      },
      { passive: true },
    );

    if ("IntersectionObserver" in window) {
      const canvasObserver = new IntersectionObserver(
        (entries) => {
          visible = entries[0]?.isIntersecting ?? true;
          if (visible) start();
          else stop();
        },
        { threshold: 0.01 },
      );
      canvasObserver.observe(hero);
    }

    document.addEventListener("visibilitychange", () => {
      if (document.hidden) stop();
      else if (visible) start();
    });

    reducedMotion.addEventListener?.("change", () => {
      stop();
      if (reducedMotion.matches) draw();
      else if (visible) start();
    });
  }

  /* ── Boot ────────────────────────────────────────────────────────────── */
  initSiteStyle();
  applyRelease(FALLBACK, false);
  loadLatestRelease();
})();
