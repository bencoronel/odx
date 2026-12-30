import { useMemo } from "react";
import type { Environment, Plugin, PluginTableView as PluginTableViewDef } from "../ipc";
import PluginPage, { type PluginContext } from "../PluginPage";
import type { Table } from "../table";

/** An enabled plugin table view that applies to a Terminal result's model and environment. */
export type TableViewMatch = { plugin: Plugin; view: PluginTableViewDef };

/** Enabled `table_view` plugins whose environment scope includes `environment`, with all of their declared views. */
export function environmentTableViews(plugins: Plugin[] | undefined, environment: string | undefined): TableViewMatch[] {
  if (!plugins || !environment) return [];
  return plugins.flatMap((plugin) => {
    if (!plugin.enabled || !plugin.placements.includes("table_view")) return [];
    if (!plugin.permissions.includes("odoo:read")) return [];
    if (plugin.environments?.length && !plugin.environments.includes(environment)) return [];
    return (plugin.table_views ?? [])
      .filter((view) => plugin.models.includes(view.model))
      .map((view) => ({ plugin, view }));
  });
}

/** Enabled `table_view` plugins that render Terminal tables of `model` on `environment`. */
export function matchingTableViews(plugins: Plugin[] | undefined, model: string | undefined, environment: string | undefined): TableViewMatch[] {
  if (!model) return [];
  return environmentTableViews(plugins, environment).filter(({ view }) => view.model === model);
}

/** Numeric record ids in the table's `id` column, in row order. */
export function tableRowIds(table: Table): number[] {
  const idColumn = table.columns.indexOf("id");
  if (idColumn < 0) return [];
  return table.rows.map((row) => row[idColumn]).filter((id): id is number => Number.isInteger(id));
}

/** A plugin table view mounted inside the Terminal: same sandbox and bridge permissions as its page, with the
 * already-redacted rows the Terminal received passed through `odx.context`. */
export function PluginTableView({ match, environment, envs, table, openShell }: {
  match: TableViewMatch;
  environment: Pick<Environment, "id" | "name">;
  envs: Environment[];
  table: Table;
  openShell: (environment: string, command?: string) => void;
}) {
  const context = useMemo<PluginContext>(() => ({
    surface: "table_view",
    environment: environment.id,
    model: table.model ?? "",
    rows: table.rows,
    columns: table.columns,
    ids: tableRowIds(table),
  }), [environment.id, table.model, table.rows, table.columns]);
  return <div className="flex flex-col h-[420px] max-h-[60vh] min-h-[240px] border border-line rounded-md overflow-hidden bg-surface-2 cursor-auto"
    data-plugin-table-view={match.plugin.id}>
    <PluginPage plugin={match.plugin} envs={envs} context={context} embedded fill openShell={openShell} />
  </div>;
}
