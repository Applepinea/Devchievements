import { useEffect, useState, type CSSProperties } from "react";
import { invoke } from "../ipc";
import { setLanguage, t, tf } from "../i18n";
import { achievementName, rarityUnlockedLine } from "../achievement-text";

interface Payload {
  title: string;
  body: string;
  rarity: string;
  others: string[];
  /** Custom icon for this achievement, resolved by the app. */
  iconUrl?: string | null;
  /** Appearance values, filled by the app from the saved style. */
  style?: PopupRender | null;
  /** The leading item's id, for a localised name. */
  id?: string;
  /** The ids behind `others`, in order. */
  otherIds?: string[];
  /** Rarity as a stable key (`rare`). */
  rarityKey?: string;
  /** False in privacy mode: the copy was made generic on purpose and stays so. */
  localize?: boolean;
  /** `achievement` or `digest`. */
  kind?: string;
  /** For a digest, how many rewards it summarises. */
  count?: number;
}

/**
 * The words on the popup, in the window's language.
 *
 * Rust sends English text plus ids; the page names things by id so a Chinese window
 * shows "夜猫子" rather than "Night Owl". Privacy mode keeps Rust's generic copy, and
 * a user's own achievement keeps the name they gave it (an unknown id falls through).
 */
function wording(payload: Payload): { label: string; title: string; body: string } {
  if (payload.kind === "digest") {
    const n = payload.count ?? 0;
    return {
      label: t("While you were away"),
      title:
        n === 0
          ? payload.title
          : n === 1
            ? t("1 achievement unlocked")
            : tf("{n} achievements unlocked", { n }),
      body: payload.body,
    };
  }
  const isRank = (payload.id ?? "").startsWith("daily:");
  const label = isRank ? t("Daily rank reached") : t("Achievement unlocked");
  if (!payload.localize || !payload.id) {
    const body =
      payload.others.length > 0
        ? payload.body + " (+" + payload.others.length + ")"
        : payload.body;
    return { label, title: payload.title, body };
  }
  const others = payload.others.map((title, i) =>
    achievementName(payload.otherIds?.[i] ?? "", title),
  );
  return {
    label,
    title: achievementName(payload.id, payload.title),
    body:
      others.length > 0
        ? others.join(" · ")
        : rarityUnlockedLine(payload.rarityKey ?? payload.rarity),
  };
}

interface PopupRender {
  radius: number;
  iconSize: number;
  opacity: number;
  animationMs: number;
  blur: number;
  /** How long the window stays, so the fade-out ends with it. */
  displayMs: number;
  /** The language setting: a popup is a window of its own and starts in English. */
  language: string;
}

// The payload travels in the URL fragment so the popup can draw on its first frame.
// A popup that appears empty and then fills in reads as a glitch.
function readPayload(): Payload | null {
  const hash = window.location.hash.replace(/^#/, "");
  const query = hash.includes("?") ? hash.slice(hash.indexOf("?") + 1) : "";
  const params = new URLSearchParams(query);
  const raw = params.get("data");
  if (!raw) return null;
  try {
    const payload = JSON.parse(raw) as Payload;
    if (payload.style) setLanguage(payload.style.language);
    return payload;
  } catch {
    return null;
  }
}

// A monogram instead of an icon: the product has no artwork per achievement, and
// inventing one would be inventing data. The letter is derived from the name.
function monogram(title: string): string {
  const first = title.trim().charAt(0);
  return first ? first.toUpperCase() : "?";
}

/** Must match `popup-out` in styles.css. */
const FADE_OUT_MS = 420;

export default function Popup() {
  const [payload] = useState<Payload | null>(readPayload);

  useEffect(() => {
    document.documentElement.dataset.rendered = "true";
    // Spec 44.4 ends the latency budget at the first rendered frame, and only the
    // page knows when that happened. Two frames: the first confirms the commit,
    // the second that a frame containing it has been painted.
    let cancelled = false;
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        if (cancelled) return;
        // A failure here costs a measurement, never the popup itself.
        invoke("popup_painted").catch(() => undefined);
      });
    });
    return () => {
      cancelled = true;
    };
  }, []);

  if (!payload) return <div className="popup" />;
  const words = wording(payload);

  // Inline custom properties rather than a stylesheet rewrite: the values change per
  // notification, and a class-based approach would need one class per combination.
  const style = payload.style;
  const cssVars = style
    ? ({
        "--popup-radius": style.radius + "px",
        "--popup-icon": style.iconSize + "px",
        "--popup-opacity": String(style.opacity / 100),
        "--popup-anim": style.animationMs + "ms",
        "--popup-blur": style.blur + "px",
        "--popup-leave": Math.max(0, style.displayMs - FADE_OUT_MS) + "ms",
      } as CSSProperties)
    : undefined;

  return (
    <div className={"popup rarity-" + (payload.rarityKey ?? "common")} style={cssVars}>
      <div className="popup-icon">
        {payload.iconUrl ? (
          // The image is decorative: the achievement name carries the meaning, so
          // a failed load degrades silently rather than showing a broken icon.
          <img
            className="popup-image"
            src={payload.iconUrl}
            alt=""
            onError={(e) => {
              (e.currentTarget as HTMLImageElement).style.display = "none";
            }}
          />
        ) : (
          <span className="popup-monogram">{payload.kind === "digest" && payload.count ? payload.count : monogram(words.title)}</span>
        )}
      </div>
      <div className="popup-text">
        <div className="popup-label">{words.label}</div>
        <div className="popup-title">{words.title}</div>
        <div className="popup-body">{words.body}</div>
      </div>
    </div>
  );
}
