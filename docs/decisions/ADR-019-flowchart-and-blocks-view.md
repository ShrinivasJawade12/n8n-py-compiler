# ADR-019: Flowchart and Blocks views beside the generated code

Date: 2026-12-15 · Status: accepted

## Context
The user asked for a view like Flowgorithm (flowchart beside code) and Google Blockly (blocks
beside code), combined, on the latest Blockly.

## Decision
The "Structure and compatibility" step of the UI shows the workflow in two linked tabs with
the selected node's generated Python beside them:
- **Flowchart**: top to bottom from Start to End, Flowgorithm shapes by node kind (terminal,
  process, input/output parallelogram, decision diamond, loop hexagon, dashed AI sub-node),
  branch labels (true/false, Switch outputs), loops drawn back up the right side. Border colour
  is the node's status; amber when it has known differences. Keyboard: Tab + Enter.
- **Blocks**: Blockly-style blocks, read-only. A trigger is a hat block, steps chain;
  IF/Switch/Loop blocks hold one slot per output (labelled true/false, …); a node reached twice
  or a loop back is a "continue at" / "repeat from" block.
- Selecting in either view selects in the other and shows that node's code, problems and
  known differences. `/api/analyze` now returns each node's kind, outputs and code.

Both pictures are drawn in Rust (`src/server/views.rs`) and sent as SVG by `/api/analyze`
(`flowchart_svg`, `blocks_svg`); the user asked for all tool code in Rust, so the npm Blockly
package that a first version embedded was removed. The page keeps only a few lines of
JavaScript to insert the SVGs and link a click (or Enter) on a node to its code. Colours are the
page's CSS variables, so both views follow the light and dark themes.
