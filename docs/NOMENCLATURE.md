# Nomenclature

The names to use for Lim's parts, in the UI, docs and conversation.

**The tree holds nodes. Opening a node puts a column on the strip. The inbox collects asks.**

```mermaid
graph TD
  Lim --> Server
  Lim --> Clients["Clients: desktop, phone"]
  Server --> Tree["Tree (of nodes)"]
  Server --> Harness["Harness (runs agents)"]
  Clients --> Sidebar
  Clients --> Strip["Strip (of columns)"]
  Sidebar --> Inbox
  Sidebar --> TreeView["Tree"]
```

The diagram shows the desktop layout. The phone has its own screens.

| Term | Meaning |
|---|---|
| **Node** | Anything in the tree: note, task, agent, file, artifact or widget |
| **Tree** | All nodes, nested. Both the data and the view of it |
| **Sidebar** | The left side: the inbox above the tree |
| **Inbox** | The place that lists what needs you |
| **Ask** | One thing an agent needs from you, such as a permission, a question or a review |
| **Strip** | The horizontal row of open columns |
| **Column** | One node opened as a chat, note, review, widget or file |
| **Dashboard** | The pinned nodes, shown in place of the strip |
| **Harness** | What runs an agent, such as Claude Code or OpenCode |
| **Turn** | One prompt and what the agent did with it |

## Usage

- **Inbox** is the place; "needs you" is the state of an item in it.
- **Page** means a step or turn inside a review, not part of the layout.
- **View** is an internal word (a column's chat or review). Say "column" in the UI.
- **Tree**, not "home".
