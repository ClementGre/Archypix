import {useFixReference} from '@/stores/fixReference'
import {hasSelection, type SelectionScope, useSelectionStore} from '@/stores/selection'
import {useUIStore} from '@/stores/ui'
import {useShortcuts} from './useShortcuts'

/** The selection and thumbnail-size shortcuts of a photo grid; `scope` is what "all" means there. */
export function useGridShortcuts(scope: SelectionScope) {
    const {selectAll, invert, clear} = useSelectionStore.getState()
    const resize = (by: 1 | -1) => () => {
        const ui = useUIStore.getState()
        ui.setRowHeight(ui.rowHeight + by * 20)
    }
    // While a reference photo is being picked, the selection is that reference.
    const onSelection = (run: () => void) => () => !useFixReference.getState().active && run()
    useShortcuts({
        selectAll: onSelection(() => selectAll(scope)),
        invertSelection: onSelection(() => invert(scope)),
        clearSelection: () => hasSelection(useSelectionStore.getState()) && onSelection(clear)(),
        larger: resize(1),
        smaller: resize(-1),
    })
}
