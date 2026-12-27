import {useQuery} from '@tanstack/react-query'
import {Download, Loader2, X} from 'lucide-react'
import {apiErrorMessage} from '@/api/client'
import {Button} from '@/components/ui/button'
import {Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {chooseSink, sinkMaxBytes} from '@/lib/saveStream'
import {formatBytes} from '@/lib/utils'
import {safeFileName} from '@/lib/zipDownload'
import {type DownloadRequest, totalBytes, useDownloadStore} from '@/stores/download'

/** Status bar: the running batch download (feature 46), and the dialog that starts one. */
export function Downloads() {
    const request = useDownloadStore((s) => s.request)
    const job = useDownloadStore((s) => s.job)
    const cancel = useDownloadStore((s) => s.cancel)
    const percent = job && Math.min(100, Math.floor((job.bytes ? job.doneBytes / job.bytes : job.doneFiles / job.files) * 100))

    return (
        <>
            {job && (
                <span className="flex shrink-0 items-center gap-1.5 text-foreground"
                      title={`${job.name}: ${job.doneFiles} of ${job.files} files, ${formatBytes(job.doneBytes)} of ${formatBytes(job.bytes)}. Keep this tab open.`}>
                    <Download className="h-3 w-3 text-primary"/>
                    <span className="hidden h-1.5 w-16 overflow-hidden rounded-full bg-muted sm:block" role="progressbar"
                          aria-label="Download" aria-valuenow={percent ?? 0} aria-valuemin={0} aria-valuemax={100}>
                        <span className="block h-full bg-primary" style={{width: `${percent}%`}}/>
                    </span>
                    <span className="tabular-nums">{percent}%</span>
                    <button onClick={cancel} aria-label="Cancel the download" className="rounded p-0.5 hover:bg-muted">
                        <X className="h-3 w-3"/>
                    </button>
                </span>
            )}
            {request && <DownloadDialog request={request}/>}
        </>
    )
}

function DownloadDialog({request}: { request: DownloadRequest }) {
    const dismiss = useDownloadStore((s) => s.dismiss)
    const run = useDownloadStore((s) => s.run)
    const {data: files, error} = useQuery({
        queryKey: ['download', request],
        queryFn: () => request.source.files(),
        gcTime: 0,
        staleTime: Infinity,
        retry: false,
    })
    const bytes = files ? totalBytes(files) : 0
    const split = bytes > sinkMaxBytes()

    const start = async () => {
        const named = {...request, name: safeFileName(request.name) || 'Photos'}
        const sink = await chooseSink(`${named.name}.zip`)
        if (sink) await run(named, files!, sink)
    }

    return (
        <Dialog open onOpenChange={(open) => !open && dismiss()}>
            <DialogContent className="max-w-sm">
                <DialogHeader>
                    <DialogTitle>Download {request.name}</DialogTitle>
                    <DialogDescription>
                        {error ? apiErrorMessage(error)
                            : !files ? 'Listing the files…'
                                : !files.length ? 'There is nothing to download.'
                                    : `${files.length.toLocaleString()} original file${files.length === 1 ? '' : 's'}${bytes ? `, ${formatBytes(bytes)}` : ''}, in ${split ? 'several zips' : 'a zip'}.`}
                    </DialogDescription>
                </DialogHeader>
                {!!files?.length && (
                    <p className="text-sm text-muted-foreground">Keep this tab open until the download ends.</p>
                )}
                <DialogFooter>
                    <Button variant="outline" onClick={dismiss}>Cancel</Button>
                    <Button onClick={start} disabled={!files?.length}>
                        {!files && !error ? <Loader2 className="mr-1.5 h-4 w-4 animate-spin"/> : <Download className="mr-1.5 h-4 w-4"/>}
                        Download
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    )
}
