<div align="center">

<img src="apps/desktop/src-tauri/icons/icon.png" alt="Logotipo de Odx" width="112" />

# Odx

**Deja que los agentes de IA trabajen en Odoo sin darles tus contraseñas ni la última palabra.**

[English](README.md) • **Español**

[![Release](https://img.shields.io/github/v/release/bencoronel/odx?include_prereleases&label=release)](https://github.com/bencoronel/odx/releases)
[![Platform](https://img.shields.io/badge/platform-Linux%20x86--64-blue)](#instalación)
[![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-green)](LICENSE)

[Instalación](#instalación) • [Conectar un agente](#conectar-un-agente) • [Qué puedes hacer](#qué-puedes-hacer) • [Herramientas](#herramientas-mcp) • [Guía (en inglés)](docs/guide.md) • [Plugins (en inglés)](docs/plugins.md) • [Roadmap](#roadmap)

<img src="docs/images/es/approvals.png" alt="Página Aprobaciones: un agente pide cambiar un cliente en producción, con el valor actual y el nuevo de cada campo" width="900" />

</div>

Odx es una aplicación de escritorio que se sitúa entre los agentes de IA, como Claude Code y Codex, y tus
entornos de Odoo. Los agentes reciben un conjunto de herramientas de Odoo por MCP. Tú conservas las
credenciales, decides qué pueden escribir y ves cada llamada que hacen.

```mermaid
flowchart LR
    agent["Agente de IA"] -- "MCP (stdio)" --> odx["Odx (escritorio)"]
    odx -- "XML-RPC / JSON-RPC / JSON-2" --> odoo["Odoo"]
    odx --- vault[("Almacén cifrado")]
    odx --- you(["Tú: modos de escritura, aprobaciones"])
```

> [!NOTE]
> Odx es una herramienta personal que estoy creando para trabajar con Odoo más cómodamente, y se comparte tal
> cual. Todavía es joven: una versión nueva puede traer cambios incompatibles.

## Instalación

Odx funciona en Linux x86-64 con glibc 2.35 o posterior (Ubuntu 22.04, Debian 12, Fedora 36 y posteriores).
Descarga un paquete y su archivo `.sha256` desde [Releases](https://github.com/bencoronel/odx/releases) y
ejecuta los comandos del tuyo en la carpeta de descargas.

AppImage, que se actualiza sola:

```bash
sha256sum -c odx-linux-x86_64.AppImage.sha256
chmod +x odx-linux-x86_64.AppImage
./odx-linux-x86_64.AppImage
```

Debian y Ubuntu:

```bash
sha256sum -c odx-linux-amd64.deb.sha256
sudo apt install ./odx-linux-amd64.deb
```

Fedora y RHEL:

```bash
sha256sum -c odx-linux-x86_64.rpm.sha256
sudo dnf install ./odx-linux-x86_64.rpm
```

Con el `.deb` y el `.rpm`, Odx avisa de cada versión nueva y muestra el comando para instalarla.

La primera vez, crea la contraseña del almacén. Después añade un entorno de Odoo en **Entornos**.

## Conectar un agente

Odx debe estar abierto y desbloqueado mientras trabaja un agente; si se bloquea o se reinicia, la conexión
del agente se recupera sola después. Abre **MCP** en Odx:

- **Claude Code o Codex:** añade Odx al agente con un clic. Odx detecta si el agente está instalado y avisa
  si se registró desde otra ruta, por ejemplo tras mover la AppImage.
- **Cualquier otro cliente MCP:** copia el fragmento JSON de esa misma página. Tiene esta forma, con la ruta
  de tu ejecutable de Odx:

```json
{
  "mcpServers": {
    "odx": {
      "command": "/home/tu-usuario/Applications/odx-linux-x86_64.AppImage",
      "args": ["mcp-stdio"]
    }
  }
}
```

Para registrarlo a mano:

```bash
# Claude Code
claude mcp add --transport stdio --scope user odx -- /ruta/a/odx-linux-x86_64.AppImage mcp-stdio

# Codex inicia los servidores MCP con un entorno reducido: hay que pasarle XDG_RUNTIME_DIR
codex mcp add odx --env XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" -- /ruta/a/odx-linux-x86_64.AppImage mcp-stdio
```

Todos los agentes locales comparten un perfil. En la misma página, elige a qué entornos llegan y si solo
pueden leer o también pedir escrituras.

> [!IMPORTANT]
> El perfil local empieza con acceso a todos los entornos, incluidas las peticiones de escritura. Limítalo
> antes de conectar un agente si algún entorno debe quedar fuera. Los modos de escritura se aplican igualmente.

Después pide las cosas con tus palabras, y el agente elige las herramientas:

> - Lista los entornos de Odoo que puedes usar.
> - En staging, busca las 10 empresas con más facturas abiertas y muestra sus totales.
> - Compara los registros de product.template entre staging y producción por XML ID.
> - Pon el teléfono +34 600 000 000 al res.partner 42 de staging.

## Qué puedes hacer

### Decidir qué escriben los agentes

Cada entorno tiene un modo de escritura y unas notas que los agentes leen antes de trabajar en él («pregunta
antes de tocar facturas»).

| Modo | Crear, escribir, llamar | Borrar |
| --- | --- | --- |
| Lectura | Se rechaza | Se rechaza |
| Aprobación | Cada petición te espera | Necesita aprobación |
| Temporal | Directo hasta que acaba el tiempo; después, solo lectura | Necesita aprobación |
| Permanente | Directo hasta que cambies el modo | Necesita aprobación |

<img src="docs/images/es/environments.png" alt="Página Entornos: entornos de producción, pruebas y desarrollo con su modo de escritura y las notas para agentes" width="900" />

Una petición en espera muestra los registros y los valores que va a cambiar. Apruébala, corrige antes sus
valores o recházala con un motivo que el agente puede leer. Recibes una notificación de escritorio, y el punto
blanco del icono de la bandeja se pone rojo mientras algo te espera.

Las [reglas](docs/guide.md#rules) van más allá: aprueban solas las escrituras conocidas, o bloquean modelos y
campos, incluso para leer.

### Ver todo lo que han hecho

**Actividad** registra cada llamada con su cliente, entorno, argumentos, resultado y duración. Puedes deshacer
un `write` desde su entrada, viendo antes qué valores vuelven atrás.

<img src="docs/images/es/activity.png" alt="Página Actividad: lista de llamadas con su resultado y los argumentos de la seleccionada" width="900" />

### Trabajar codo con codo en la Terminal

Una consola de comandos de Odoo con un entorno por pestaña. La compartes con tus agentes: pueden leer una
pestaña y ejecutar comandos en ella, y las escrituras te piden confirmación ahí mismo. Consulta los
[comandos](docs/guide.md#use-the-terminal).

<img src="docs/images/es/terminal.png" alt="Página Terminal: una búsqueda de clientes, un recuento y un total agrupado ejecutados por un agente" width="900" />

### Crear dashboards

Pide un dashboard a tu agente o créalo tú: cifras, gráficos, tablas y tablas dinámicas que leen en directo uno
o varios entornos, con filtros y alertas programadas.

<img src="docs/images/es/dashboard.png" alt="Dashboard con cifras de ventas, ventas por mes, ventas por comercial y los pedidos más grandes" width="900" />

### Y además

- **Almacén cifrado:** se abre con tu contraseña. Se bloquea al suspender el equipo o bloquear la pantalla, y
  conserva las siete últimas copias diarias.
- **Plugins:** páginas, herramientas, flujos de acceso, paquetes de reglas y comprobaciones de estado que tu
  agente puede escribir por ti. Quedan apagados hasta que los revisas. Consulta la
  [referencia de plugins](docs/plugins.md).
- **Temas:** claro, oscuro o uno hecho por tu agente.
- **Cualquier conexión:** XML-RPC, JSON-RPC y JSON-2 (Odoo 19+), con tus cabeceras, contexto y proxy.
- **Español e inglés**, con paleta de comandos en Ctrl+K.

## Herramientas MCP

| Grupo | Herramientas |
| --- | --- |
| Entornos | `envs`, `whoami` |
| Leer | `search_read`, `read`, `search_count`, `name_search`, `read_group`, `ref`, `wait` |
| Inspeccionar | `fields`, `models`, `view`, `access`, `history`, `compare`, `onchange` |
| Archivos | `download` (campos binarios, como los adjuntos, a un archivo local), `upload` (un archivo local como adjunto o a un campo binario), `export_csv` |
| Escribir | `create`, `write`, `unlink`, `call`, `batch_write`, `copy_changes`, `approval_status` |
| Terminal | `terminals`, `terminal_run` |
| Mostrar al usuario | `show`, `show_table`, `open_record` |
| Dashboards | `dashboards`, `dashboard_run`, `dashboard_save`, `dashboard_patch_widget`, `dashboard_delete` |
| Vistas guardadas | `views`, `view_run`, `view_save` |
| Plugins | `plugins`, `plugin_run`, `plugin_logs`, `plugin_events`, `plugin_save`, `plugin_restore`, `plugin_delete` |
| Temas | `themes`, `theme_apply`, `theme_save`, `theme_delete` |
| Ayuda para crear | `guide` (formatos de plugins, dashboards y temas) |

**51 herramientas MCP:** las que llaman a Odoo reciben `env`, un nombre de entorno de `envs` (`compare` recibe
`env_a` y `env_b`; `copy_changes`, `env_from` y `env_to`), y aceptan un `context` de Odoo opcional.
`search_read`, `read`, `read_group`, `history`, `view`, `compare` y `call` pueden guardar los resultados grandes
en un archivo local con `to_file` en lugar de devolverlos en la respuesta.

## Ayuda

- **Algo no funciona:** consulta la [solución de problemas](docs/guide.md#troubleshooting). **Actividad** es la
  forma más rápida de ver qué hizo realmente un agente.
- **Has encontrado un error:** abre una [incidencia](https://github.com/bencoronel/odx/issues) y adjunta el
  archivo de **Ajustes → General → Exportar registro**. No contiene credenciales ni datos de Odoo.

## Roadmap

Hoy Odx funciona en un equipo y para una persona. El plan es que pueda compartirlo un equipo de trabajo. Nada
de esto está disponible todavía, y no hay fechas:

- **Modo servidor:** ejecutar Odx en un servidor, para que agentes y personas se conecten a distancia por MCP
  en lugar de tener cada uno su copia y sus credenciales.
- **Usuarios y permisos:** cada usuario con su propio acceso: a qué entornos llega, qué puede leer o escribir y
  quién aprueba. Cada llamada queda registrada a su nombre.
- **Gateway de API:** una API HTTP con tokens, para que scripts y otros programas lleguen a Odoo a través de
  Odx con los mismos permisos, reglas, aprobaciones y registro de actividad. Hay una primera versión en el
  código, solo para el propio equipo, pero la aplicación no la inicia.
- **Perfiles por agente:** un acceso distinto para cada agente. Hoy todos los agentes locales comparten uno.
- **Informes de Odoo:** generar y descargar informes PDF, como facturas o albaranes.

Las ideas son bienvenidas en las [incidencias](https://github.com/bencoronel/odx/issues).
