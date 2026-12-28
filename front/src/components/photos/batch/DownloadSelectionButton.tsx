import {Download} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {usePictureSource} from '@/components/photos/pictureSource'
import {toApiSelection, useSelectionStore} from '@/stores/selection'
import {useDownloadStore} from '@/stores/download'

/** Downloads the current selection as a zip (feature 46), from the library or a public share. */
export function DownloadSelectionButton() {
    const {canDownload, downloadMany} = usePictureSource()
    const ask = useDownloadStore((s) => s.ask)
    if (!canDownload) return null
    return (
        <Button
            variant="ghost"
            size="icon"
            className="ml-auto shrink-0 text-muted-foreground hover:text-foreground"
            title="Download selection"
            aria-label="Download selection"
            onClick={() => ask('Photos', downloadMany(toApiSelection(useSelectionStore.getState())))}
        >
            <Download className="h-4 w-4"/>
        </Button>
    )
}
