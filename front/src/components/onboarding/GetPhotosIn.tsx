// The ways to get photos in (feature 41 §3): upload, sync the phone over WebDAV, install the app.
import {Download, Smartphone, Upload} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {WebdavDialog} from '@/components/hierarchies/WebdavDialog'
import {useHierarchies} from '@/hooks/useHierarchies'
import {useUploadStore} from '@/stores/upload'
import {install, useInstallMode} from '@/lib/pwa'

/** The starter Library's name (backend `services::starter`). */
const LIBRARY = 'Library'

export function GetPhotosIn({onAction}: { onAction?: () => void }) {
    const openUpload = useUploadStore((s) => s.openDialog)
    const {data: hierarchies} = useHierarchies()
    const installMode = useInstallMode()
    const library = hierarchies?.find((h) => h.name === LIBRARY)
    return (
        <div className="flex flex-wrap justify-center gap-2">
            <Button size="sm" className="gap-1.5" onClick={() => {
                onAction?.()
                openUpload()
            }}>
                <Upload className="h-4 w-4"/> Upload photos
            </Button>
            {library && (
                <WebdavDialog hierarchyId={library.id} trigger={
                    <Button size="sm" variant="outline" className="gap-1.5">
                        <Smartphone className="h-4 w-4"/> Sync my phone
                    </Button>
                }/>
            )}
            {installMode && (
                <Button size="sm" variant="outline" className="gap-1.5" onClick={() => void install()}>
                    <Download className="h-4 w-4"/> Install the app
                </Button>
            )}
        </div>
    )
}
