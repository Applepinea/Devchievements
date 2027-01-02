/**
 * The Achievement Builder (spec 22).
 *
 * # What this page is and is not
 *
 * A form that builds the rule, shows the JSON it will send, and lets the user edit
 * that JSON directly. Every path goes through `add_achievement` /
 * `update_achievement`, so the limits (depth 5, 50 conditions, step budget, scope and
 * asset checks) are enforced once, in Rust, and cannot be bypassed by whichever editor
 * the user prefers.
 *
 * # What spec 22 asks for, and where each piece is
 *
 * - name, description, image, sound, rarity, hidden, repeatable: the "Presentation"
 *   block;
 * - event type and count, consecutive days, AND / OR: the conditions;
 * - time range and repositories: the "Counts" block (the rule's scope);
 * - history: spec 13.3 says a user rule asks when it is created, so saving asks
 *   whether existing history counts (a silent backfill) or only what comes next
 *   (expressed as a start date, which the rule then visibly carries).
 *
 * The form covers one level of AND/OR; the JSON box covers deeper nesting.
 */

import { useCallback, useEffect, useMemo, useState } from "react";

import {
  addAchievement,
  availableSounds,
  listAchievements,
  listAssets,
  listBuiltinAchievements,
  listRepositoryChoices,
  removeAchievement,
  updateAchievement,
  type BuiltinAchievementSummary,
  type Rarity,
  type RepositoryChoice,
  type RuleExpr,
  type RuleScope,
  type UserAchievement,
  type UserMetric,
} from "../ipc";
import { t, tf } from "../i18n";
import { achievementDescription, achievementName, rarityName } from "../achievement-text";

/** The metrics the rule model understands, in the order the editor lists them. */
const METRICS: UserMetric[] = [
  "commits",
  "daily_commits",
  "streak_days",
  "active_days",
  "repositories",
  "pull_requests_merged",
  "releases",
  "issues_opened",
  "repositories_created",
  "stars_given",
];

/** The label for a metric. A switch of literals so the i18n check can see every one. */
function metricLabel(metric: UserMetric): string {
  switch (metric) {
    case "commits":
      return t("Commits");
    case "daily_commits":
      return t("Commits in one day");
    case "streak_days":
      return t("Consecutive active days");
    case "active_days":
      return t("Active days");
    case "repositories":
      return t("Repositories with commits");
    case "pull_requests_merged":
      return t("Merged pull requests");
    case "releases":
      return t("Releases");
    case "issues_opened":
      return t("Issues opened");
    case "repositories_created":
      return t("Repositories created");
    case "stars_given":
      return t("Stars given");
  }
}

const RARITIES: Rarity[] = ["common", "uncommon", "rare", "epic", "legendary"];
const IMAGE_FORMATS = ["png", "jpg", "jpeg", "webp", "svg"];

const MAX_CONDITIONS = 50;
const MAX_DEPTH = 5;

function condition(metric: UserMetric, atLeast: number): RuleExpr {
  return { op: "condition", metric, at_least: atLeast };
}

/** A slug, because the id has to be one: `definition::validate` refuses anything else. */
function slugify(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);
}

/** How deep a rule nests, so the page can warn before Rust refuses it. */
function depthOf(rule: RuleExpr): number {
  if (rule.op === "condition") return 1;
  return 1 + Math.max(0, ...rule.children.map(depthOf));
}

/** How many conditions a rule has in total. */
function conditionsOf(rule: RuleExpr): number {
  if (rule.op === "condition") return 1;
  return rule.children.reduce((sum, child) => sum + conditionsOf(child), 0);
}

/** Today as `YYYY-MM-DD` in the machine's local calendar. */
function today(): string {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  return now.getFullYear() + "-" + pad(now.getMonth() + 1) + "-" + pad(now.getDate());
}

/** The flat rows the form can show for a stored rule, or null if it nests deeper. */
function rowsOf(rule: RuleExpr): { combinator: "all" | "any"; rows: Row[] } | null {
  if (rule.op === "condition") {
    return { combinator: "all", rows: [{ metric: rule.metric, atLeast: rule.at_least }] };
  }
  const rows: Row[] = [];
  for (const child of rule.children) {
    if (child.op !== "condition") return null;
    rows.push({ metric: child.metric, atLeast: child.at_least });
  }
  return { combinator: rule.op, rows };
}

interface Row {
  metric: UserMetric;
  atLeast: number;
}

export default function Builder() {
  const [builtins, setBuiltins] = useState<BuiltinAchievementSummary[]>([]);
  const [stored, setStored] = useState<UserAchievement[]>([]);
  const [repositories, setRepositories] = useState<RepositoryChoice[]>([]);
  const [sounds, setSounds] = useState<string[]>([]);
  const [images, setImages] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState("");

  // The form state. Kept as a list even when the combinator is "all" so switching
  // between AND and OR does not lose the conditions the user typed.
  const [editing, setEditing] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [id, setId] = useState("");
  const [idTouched, setIdTouched] = useState(false);
  const [combinator, setCombinator] = useState<"all" | "any">("all");
  const [rows, setRows] = useState<Row[]>([{ metric: "commits", atLeast: 10 }]);
  const [rarity, setRarity] = useState<Rarity>("common");
  const [hidden, setHidden] = useState(false);
  const [repeatable, setRepeatable] = useState(false);
  const [sound, setSound] = useState("");
  const [image, setImage] = useState("");
  const [scopeRepos, setScopeRepos] = useState<string[]>([]);
  const [fromDate, setFromDate] = useState("");
  const [toDate, setToDate] = useState("");
  const [history, setHistory] = useState<"include" | "from-today">("include");
  const [json, setJson] = useState("");
  const [jsonTouched, setJsonTouched] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const [list, catalogue, repos, soundIds, assets] = await Promise.all([
        listAchievements(),
        listBuiltinAchievements(),
        listRepositoryChoices().catch(() => [] as RepositoryChoice[]),
        availableSounds().catch(() => [] as string[]),
        listAssets().catch(() => []),
      ]);
      setStored(list);
      setBuiltins(catalogue);
      setRepositories(repos);
      setSounds(soundIds);
      setImages(assets.filter((a) => IMAGE_FORMATS.includes(a.format)).map((a) => a.name));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The rule the form currently describes.
  const rule = useMemo<RuleExpr>(() => {
    const conditions = rows.map((r) => condition(r.metric, r.atLeast));
    const first = conditions[0];
    if (!first) return condition("commits", 1);
    if (conditions.length === 1) return first;
    return { op: combinator, children: conditions };
  }, [rows, combinator]);

  // "Only what comes next" is written into the rule as a start date, so the choice is
  // visible later instead of being an invisible flag.
  const effectiveFrom = history === "from-today" && !editing && !fromDate ? today() : fromDate;

  const scope = useMemo<RuleScope>(() => {
    const out: RuleScope = {};
    if (scopeRepos.length > 0) out.repositories = scopeRepos;
    if (effectiveFrom) out.fromDate = effectiveFrom;
    if (toDate) out.toDate = toDate;
    return out;
  }, [scopeRepos, effectiveFrom, toDate]);

  // The definition that will be sent: the JSON box wins once it is edited, because
  // that is the escape hatch for anything the form cannot express.
  const definition = useMemo(() => {
    if (jsonTouched) return json;
    const body: Record<string, unknown> = {
      id: id || slugify(name || "my-achievement"),
      name: name || "My Achievement",
      description,
      rule,
      rarity,
      hidden,
      repeatable,
    };
    if (sound) body.sound = sound;
    if (image) body.image = image;
    if (Object.keys(scope).length > 0) body.scope = scope;
    return JSON.stringify(body, null, 2);
  }, [jsonTouched, json, id, name, description, rule, rarity, hidden, repeatable, sound, image, scope]);

  // Show what the form produced, but never overwrite what the user typed.
  useEffect(() => {
    if (!jsonTouched) setJson(definition);
  }, [definition, jsonTouched]);

  // Local warnings. Rust refuses these too; saying so here saves a round trip and
  // explains the limit before the user hits it.
  const problems: string[] = [];
  const depth = depthOf(rule);
  const conditions = conditionsOf(rule);
  const targetId = id || slugify(name);
  if (depth > MAX_DEPTH) problems.push(tf("The rule nests {depth} levels deep; the limit is {limit}.", { depth, limit: MAX_DEPTH }));
  if (conditions > MAX_CONDITIONS) problems.push(tf("The rule has {count} conditions; the limit is {limit}.", { count: conditions, limit: MAX_CONDITIONS }));
  if (builtins.some((b) => b.id === targetId)) {
    problems.push(t("That id belongs to a built-in achievement."));
  }
  if (!editing && stored.some((s) => s.id === targetId)) {
    problems.push(t("You already have an achievement with that id."));
  }
  if (hidden && repeatable) {
    problems.push(t("A repeatable achievement cannot be hidden: it has no single unlock to reveal it."));
  }
  if (fromDate && toDate && fromDate > toDate) {
    problems.push(t("The time range starts after it ends."));
  }

  const reset = () => {
    setEditing(null);
    setName("");
    setDescription("");
    setId("");
    setIdTouched(false);
    setCombinator("all");
    setRows([{ metric: "commits", atLeast: 10 }]);
    setRarity("common");
    setHidden(false);
    setRepeatable(false);
    setSound("");
    setImage("");
    setScopeRepos([]);
    setFromDate("");
    setToDate("");
    setHistory("include");
    setJsonTouched(false);
  };

  const save = async () => {
    setError(null);
    setNotice("");
    try {
      const parsed: unknown = JSON.parse(definition);
      const includeHistory = history === "include";
      const saved = editing
        ? await updateAchievement(parsed, includeHistory)
        : await addAchievement(parsed, includeHistory);
      setNotice(
        saved.backfilled
          ? tf("Saved {id}. Your history already meets it, so it is unlocked (quietly, as history).", { id: saved.id })
          : editing
            ? tf("Saved {id} as version {version}.", { id: saved.id, version: saved.version })
            : tf("Saved {id}.", { id: saved.id }),
      );
      reset();
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const edit = (achievement: UserAchievement) => {
    reset();
    setEditing(achievement.id);
    setName(achievement.name);
    setDescription(achievement.description);
    setId(achievement.id);
    setIdTouched(true);
    setRarity(achievement.rarity ?? "common");
    setHidden(achievement.hidden ?? false);
    setRepeatable(achievement.repeatable ?? false);
    setSound(achievement.sound ?? "");
    setImage(achievement.image ?? "");
    setScopeRepos(achievement.scope?.repositories ?? []);
    setFromDate(achievement.scope?.fromDate ?? "");
    setToDate(achievement.scope?.toDate ?? "");
    // Editing never re-judges history unless asked: the rule already had its chance.
    setHistory("from-today");
    const flat = rowsOf(achievement.rule);
    if (flat) {
      setCombinator(flat.combinator);
      setRows(flat.rows);
    } else {
      // Deeper than the form shows: edit it as JSON.
      setJson(
        JSON.stringify(
          {
            id: achievement.id,
            name: achievement.name,
            description: achievement.description,
            rule: achievement.rule,
            rarity: achievement.rarity,
            hidden: achievement.hidden,
            repeatable: achievement.repeatable,
            sound: achievement.sound,
            image: achievement.image,
            scope: achievement.scope,
          },
          null,
          2,
        ),
      );
      setJsonTouched(true);
    }
  };

  const remove = async (achievementId: string) => {
    setError(null);
    setNotice("");
    try {
      await removeAchievement(achievementId);
      setNotice(tf("Deleted {id}. An achievement it already unlocked stays unlocked.", { id: achievementId }));
      if (editing === achievementId) reset();
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  const updateRow = (index: number, patch: Partial<Row>) => {
    setRows((current) => current.map((row, i) => (i === index ? { ...row, ...patch } : row)));
    setJsonTouched(false);
  };

  return (
    <div className="page">
      <h2>{t("Achievement builder")}</h2>
      <p className="muted">
        {t("A user achievement is a rule, not code. It is judged on the statistics its scope selects, counted the same way the built-in achievements are, at the moment an event is ingested.")}
      </p>

      <h3>{editing ? tf("Editing {id}", { id: editing }) : t("New achievement")}</h3>

      <div className="row">
        <label className="field">
          <span>{t("Name")}</span>
          <input
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              if (!idTouched) setId(slugify(e.target.value));
              setJsonTouched(false);
            }}
            placeholder={t("Ten commits in a day")}
          />
        </label>
        <label className="field">
          <span>{t("Id")}</span>
          <input
            value={id}
            disabled={editing !== null}
            onChange={(e) => {
              setId(slugify(e.target.value));
              setIdTouched(true);
              setJsonTouched(false);
            }}
            placeholder="ten-commits-in-a-day"
          />
        </label>
      </div>

      <label className="field">
        <span>{t("Description")}</span>
        <input
          value={description}
          onChange={(e) => {
            setDescription(e.target.value);
            setJsonTouched(false);
          }}
        />
      </label>

      <h3>{t("Presentation")}</h3>
      <div className="row">
        <label className="field">
          <span>{t("Rarity")}</span>
          <select
            value={rarity}
            onChange={(e) => {
              setRarity(e.target.value as Rarity);
              setJsonTouched(false);
            }}
          >
            {RARITIES.map((r) => (
              <option key={r} value={r}>
                {rarityName(r)}
              </option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>{t("Sound")}</span>
          <select
            value={sound}
            onChange={(e) => {
              setSound(e.target.value);
              setJsonTouched(false);
            }}
          >
            <option value="">{t("Default for the rarity")}</option>
            {sounds.map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>{t("Image")}</span>
          <select
            value={image}
            onChange={(e) => {
              setImage(e.target.value);
              setJsonTouched(false);
            }}
          >
            <option value="">{t("Monogram")}</option>
            {images.map((i) => (
              <option key={i} value={i}>
                {i}
              </option>
            ))}
          </select>
        </label>
      </div>
      <p className="tiny">{t("Sounds and images come from the files imported in Settings.")}</p>
      <label className="row">
        <input
          type="checkbox"
          checked={hidden}
          onChange={(e) => {
            setHidden(e.target.checked);
            setJsonTouched(false);
          }}
        />
        <span>{t("Hidden until unlocked")}</span>
      </label>
      <label className="row">
        <input
          type="checkbox"
          checked={repeatable}
          onChange={(e) => {
            setRepeatable(e.target.checked);
            setJsonTouched(false);
          }}
        />
        <span>{t("Repeatable: fire every time an event makes the rule true")}</span>
      </label>

      <h3>{t("Conditions")}</h3>
      <div className="row">
        <label className="field">
          <span>{t("Combine conditions with")}</span>
          <select
            value={combinator}
            onChange={(e) => {
              setCombinator(e.target.value as "all" | "any");
              setJsonTouched(false);
            }}
          >
            <option value="all">{t("all of them (AND)")}</option>
            <option value="any">{t("any of them (OR)")}</option>
          </select>
        </label>
      </div>

      <ul className="events" data-testid="builder-conditions">
        {rows.map((row, index) => (
          <li key={index}>
            <select
              value={row.metric}
              onChange={(e) => updateRow(index, { metric: e.target.value as UserMetric })}
            >
              {METRICS.map((m) => (
                <option key={m} value={m}>
                  {metricLabel(m)}
                </option>
              ))}
            </select>
            <span>{t("at least")}</span>
            <input
              type="number"
              min={1}
              value={row.atLeast}
              onChange={(e) => updateRow(index, { atLeast: Math.max(1, Number(e.target.value)) })}
            />
            <button
              className="ghost"
              onClick={() => {
                setRows((current) => current.filter((_, i) => i !== index));
                setJsonTouched(false);
              }}
            >
              {t("Remove")}
            </button>
          </li>
        ))}
      </ul>
      <div className="row">
        <button
          onClick={() => {
            setRows((current) => [...current, { metric: "commits", atLeast: 1 }]);
            setJsonTouched(false);
          }}
        >
          {t("Add condition")}
        </button>
      </div>

      <h3>{t("Counts")}</h3>
      <p className="muted">
        {t("Leave everything empty to count all your activity. A range or a set of repositories narrows what this rule sees; built-in achievements are never affected.")}
      </p>
      <div className="row">
        <label className="field">
          <span>{t("From")}</span>
          <input
            type="date"
            value={fromDate}
            onChange={(e) => {
              setFromDate(e.target.value);
              setJsonTouched(false);
            }}
          />
        </label>
        <label className="field">
          <span>{t("To")}</span>
          <input
            type="date"
            value={toDate}
            onChange={(e) => {
              setToDate(e.target.value);
              setJsonTouched(false);
            }}
          />
        </label>
      </div>
      {repositories.length > 0 ? (
        <ul className="check-list" data-testid="builder-repositories">
          {repositories.map((repo) => (
            <li key={repo.id}>
              <label className="row">
                <input
                  type="checkbox"
                  checked={scopeRepos.includes(repo.id)}
                  onChange={(e) => {
                    setScopeRepos((current) =>
                      e.target.checked
                        ? [...current, repo.id]
                        : current.filter((r) => r !== repo.id),
                    );
                    setJsonTouched(false);
                  }}
                />
                <span className="mono">{repo.label}</span>
              </label>
            </li>
          ))}
        </ul>
      ) : (
        <p className="tiny">{t("No repositories recorded yet; the rule counts every repository.")}</p>
      )}

      {!editing ? (
        <>
          <h3>{t("History")}</h3>
          <label className="row">
            <input
              type="radio"
              checked={history === "include"}
              onChange={() => {
                setHistory("include");
                setJsonTouched(false);
              }}
            />
            <span>{t("Count what I have already done (if it already holds, it unlocks quietly)")}</span>
          </label>
          <label className="row">
            <input
              type="radio"
              checked={history === "from-today"}
              onChange={() => {
                setHistory("from-today");
                setJsonTouched(false);
              }}
            />
            <span>{t("Only count from today")}</span>
          </label>
        </>
      ) : null}

      <h3>{t("JSON")}</h3>
      <p className="muted">
        {t("The rule the form built, and the escape hatch: edit it directly for nesting the form cannot express. Saved rules are validated either way, so the limits hold.")}
      </p>
      <textarea
        className="json-editor"
        data-testid="builder-json"
        rows={14}
        value={json}
        onChange={(e) => {
          setJson(e.target.value);
          setJsonTouched(true);
        }}
      />

      {problems.length > 0 ? (
        <ul className="problems" data-testid="builder-problems">
          {problems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      ) : null}

      <div className="row">
        <button disabled={problems.length > 0} onClick={() => void save()}>
          {t("Save achievement")}
        </button>
        <button
          onClick={() => {
            setJsonTouched(false);
            setError(null);
            setNotice("");
          }}
        >
          {t("Reset to the form")}
        </button>
        {editing ? <button onClick={reset}>{t("Cancel")}</button> : null}
      </div>

      {notice ? <p className="muted" data-testid="builder-notice">{notice}</p> : null}
      {error ? <p className="error" data-testid="builder-error">{error}</p> : null}

      <h3>{t("Your achievements")}</h3>
      {stored.length === 0 ? (
        <p className="muted">{t("None yet. The form above creates one, and it unlocks on the commit that satisfies it.")}</p>
      ) : (
        <ul className="events" data-testid="builder-stored">
          {stored.map((achievement) => (
            <li key={achievement.id}>
              <span className="kind">{achievement.name}</span>
              <span className="muted">
                {achievement.id} · v{achievement.version} · {rarityName(achievement.rarity)}
                {achievement.repeatable ? " · " + t("repeatable") : ""}
                {achievement.hidden ? " · " + t("hidden") : ""}
              </span>
              <span className="mono">{JSON.stringify(achievement.rule)}</span>
              <button className="secondary" onClick={() => edit(achievement)}>{t("Edit")}</button>
              <button className="ghost" onClick={() => void remove(achievement.id)}>{t("Delete")}</button>
            </li>
          ))}
        </ul>
      )}

      <h3>{t("Built-in achievements")}</h3>
      <p className="muted">
        {t("These come with the app.")}
      </p>
      <ul className="events">
        {builtins.map((b) => (
          <li key={b.id}>
            <span className="kind">{b.hidden ? t("Hidden achievement") : achievementName(b.id, b.name)}</span>
            <span className="muted">
              {b.hidden ? t("Unlock to reveal") : achievementDescription(b.id, b.description)}
            </span>
            <span className="mono">{rarityName(b.rarity)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
