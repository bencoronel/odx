import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type FieldInfo, type ModelInfo } from "../ipc";
import HeaderInput from "../HeaderInput";
import { Chip } from "../ui";

// Pickers for the widget editor: models and fields come from the widget's first environment, and each input still takes
// free text (a path such as partner_id.name, a groupby such as date:month, an order such as "date desc").

const fieldCache = new Map<string, Promise<FieldInfo[]>>();
/** A model's fields, fetched once per environment and model; a failure is not cached. */
export function loadFields(envId: string, model: string): Promise<FieldInfo[]> {
  const key = `${envId}\n${model}`;
  let found = fieldCache.get(key);
  if (!found) {
    found = ipc.dashboardFields(envId, model).catch(() => { fieldCache.delete(key); return []; });
    fieldCache.set(key, found);
  }
  return found;
}

export function useFields(envId: string | undefined, model: string): FieldInfo[] {
  const key = envId && model.trim() ? `${envId}\n${model.trim()}` : "";
  const [state, setState] = useState<{ key: string; fields: FieldInfo[] }>({ key: "", fields: [] });
  useEffect(() => {
    if (!key) return;
    const [env, name] = key.split("\n");
    let live = true;
    // Typing a model name waits for a pause before asking.
    const timer = window.setTimeout(() => void loadFields(env, name).then((fields) => { if (live) setState({ key, fields }); }), 300);
    return () => { live = false; window.clearTimeout(timer); };
  }, [key]);
  return state.key === key ? state.fields : [];
}

export const NUMERIC_TYPES = ["integer", "float", "monetary"];
export const DATE_TYPES = ["date", "datetime"];

const labelsOf = (fields: FieldInfo[]) => Object.fromEntries(fields.map((f) => [f.name, f.label]));

/** A model name, with the environment's models matching what is typed as suggestions. */
export function ModelInput({ envId, value, onChange, label, className = "mono" }: {
  envId?: string;
  value: string;
  onChange: (model: string) => void;
  label: string;
  className?: string;
}) {
  const [models, setModels] = useState<ModelInfo[]>([]);
  useEffect(() => {
    if (!envId) return;
    let live = true;
    const timer = window.setTimeout(() => {
      ipc.dashboardModels(envId, value.trim()).then((found) => { if (live) setModels(found); }, () => { if (live) setModels([]); });
    }, 250);
    return () => { live = false; window.clearTimeout(timer); };
  }, [envId, value]);
  const details = useMemo(() => Object.fromEntries(models.map((m) => [m.model, m.name])), [models]);
  return (
    <HeaderInput className={className} aria-label={label} value={value} suggestions={models.map((m) => m.model)} details={details}
      showAll onChange={onChange} onBlur={() => undefined} placeholder="account.move" />
  );
}

/** One field (or free text); `only` keeps the suggestions to some types. */
export function FieldInput({ fields, value, onChange, label, only, placeholder, className = "mono" }: {
  fields: FieldInfo[];
  value: string;
  onChange: (value: string) => void;
  label: string;
  only?: (field: FieldInfo) => boolean;
  placeholder?: string;
  className?: string;
}) {
  const shown = only ? fields.filter(only) : fields;
  return (
    <HeaderInput className={className} aria-label={label} value={value} suggestions={shown.map((f) => f.name)} details={labelsOf(shown)}
      showAll onChange={onChange} onBlur={() => undefined} placeholder={placeholder} />
  );
}

/** An ordered list of fields as chips; Enter adds what is typed, so paths past a relation work too. */
export function FieldList({ fields, value, onChange, label, placeholder }: {
  fields: FieldInfo[];
  value: string[];
  onChange: (value: string[]) => void;
  label: string;
  placeholder?: string;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState("");
  const labels = labelsOf(fields);
  const add = (name: string) => {
    const clean = name.trim();
    if (clean && !value.includes(clean)) onChange([...value, clean]);
    setDraft("");
  };
  return (
    <div className="grid gap-1">
      {value.length > 0 && (
        <div className="flex flex-wrap gap-1">
          {value.map((name) => (
            <Chip key={name} token title={labels[name]}>
              <span className="mono">{name}</span>
              <button type="button" aria-label={t("dashboards.removeValue")} onClick={() => onChange(value.filter((v) => v !== name))}>×</button>
            </Chip>
          ))}
        </div>
      )}
      <HeaderInput className="mono" aria-label={label} value={draft} placeholder={placeholder}
        suggestions={fields.map((f) => f.name).filter((n) => !value.includes(n))} details={labels} showAll
        onChange={setDraft} onPick={add} onBlur={() => undefined}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); add(draft); }
          else if (e.key === "Backspace" && !draft && value.length) onChange(value.slice(0, -1));
        }} />
    </div>
  );
}
