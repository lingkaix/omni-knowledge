import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { EditorState } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";

/** Only the editor edition supplies a draft and a mounted input surface. */
export const editor = {
  /** Split all native line endings for editing without adding an initial undo step. */
  create(doc: string) {
    return EditorState.create({
      doc,
      extensions: [
        history(),
        keymap.of([...historyKeymap, ...defaultKeymap]),
        EditorView.lineWrapping,
        EditorView.contentAttributes.of({ "aria-label": "Page body", "aria-multiline": "true" }),
      ],
    });
  },

  /** Attach the retained state. Report selection-only changes too; never reset the view during preedit. */
  mount(parent: HTMLElement, state: EditorState, update: (next: EditorState) => void) {
    const view = new EditorView({
      parent,
      state,
      dispatchTransactions(transactions, target) {
        target.update(transactions);
        update(target.state);
      },
    });
    view.focus();
    return () => view.destroy();
  },
};
