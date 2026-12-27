import {useState} from 'react'
import {useMutation, useQueryClient} from '@tanstack/react-query'
import {AlertTriangle, FilePen, FileSearch, Loader2, RefreshCw, RotateCcw, Sparkles, XCircle} from 'lucide-react'
import {toast} from 'sonner'
import {reanalyzeMl, type RecheckScope, recheckExif, regenerateThumbnails, retryMl, writeUnwrittenEdits} from '@/api/admin'
import {useAdminClient} from '@/api/adminClient'
import {Table, TableBody, TableCell, TableHead, TableHeader, TableRow} from '@/components/ui/table'
import {Button} from '@/components/ui/button'
import {Badge} from '@/components/ui/badge'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {Skeleton} from '@/components/ui/skeleton'
import {Tabs, TabsContent, TabsList, TabsTrigger} from '@/components/ui/tabs'
import {ConfirmDialog} from '@/components/common/ConfirmDialog'
import {IncompleteScanPanel} from '@/components/admin/IncompleteScanPanel'
import {useAdminJobMutations, useAdminJobs, useStaleJobs, useUnwrittenEdits} from '@/hooks/useAdmin'
import {apiErrorMessage} from '@/api/client'
import {queryKeys} from '@/lib/constants'
import {fieldLabel} from '@/lib/predicate'
import type {AdminJobResponse, JobStatus, JobType} from '@/lib/types'

const JOB_STATUS_COLORS: Record<JobStatus, string> = {
    pending: 'bg-amber-500/15 text-amber-500',
    processing: 'bg-sky-500/15 text-sky-400',
    completed: 'bg-emerald-500/15 text-emerald-500',
    failed: 'bg-red-500/15 text-red-500',
}

function JobStatusBadge({status}: { status: JobStatus }) {
    return (
        <Badge variant="secondary" className={`border-0 ${JOB_STATUS_COLORS[status]}`}>
            {status}
        </Badge>
    )
}

function formatRelative(iso: string | null): string {
    if (!iso) return '—'
    const diff = Date.now() - new Date(iso).getTime()
    const mins = Math.floor(diff / 60_000)
    if (mins < 1) return 'just now'
    if (mins < 60) return `${mins}m ago`
    const hrs = Math.floor(mins / 60)
    if (hrs < 24) return `${hrs}h ago`
    return `${Math.floor(hrs / 24)}d ago`
}

function JobActionsCell({job}: { job: AdminJobResponse }) {
    const {reset, cancel} = useAdminJobMutations()
    const isTerminal = job.status === 'completed' || job.status === 'failed'

    const handleReset = async () => {
        try {
            await reset.mutateAsync(job.id)
            toast.success('Job reset to pending')
        } catch (e) {
            toast.error('Failed to reset job', {description: apiErrorMessage(e)})
        }
    }

    const handleCancel = async () => {
        try {
            await cancel.mutateAsync(job.id)
            toast.success('Job cancelled')
        } catch (e) {
            toast.error('Failed to cancel job', {description: apiErrorMessage(e)})
        }
    }

    if (isTerminal) return null

    return (
        <div className="flex gap-1">
            <ConfirmDialog
                trigger={
                    <Button variant="ghost" size="icon" className="h-7 w-7" title="Reset job">
                        <RotateCcw className="h-3.5 w-3.5"/>
                    </Button>
                }
                title="Reset job?"
                description="Resets the job to pending and clears its retry count."
                confirmLabel="Reset"
                onConfirm={handleReset}
            />
            <ConfirmDialog
                trigger={
                    <Button variant="ghost" size="icon" className="h-7 w-7 text-destructive hover:text-destructive" title="Cancel job">
                        <XCircle className="h-3.5 w-3.5"/>
                    </Button>
                }
                title="Cancel job?"
                description="Permanently fails this job. It will not be retried."
                confirmLabel="Cancel job"
                destructive
                onConfirm={handleCancel}
            />
        </div>
    )
}

function JobsTable({jobs, isLoading}: { jobs: AdminJobResponse[] | undefined; isLoading: boolean }) {
    return (
        <div className="rounded-md border">
            <Table>
                <TableHeader>
                    <TableRow>
                        <TableHead>Type</TableHead>
                        <TableHead>User</TableHead>
                        <TableHead>Status</TableHead>
                        <TableHead>Retries</TableHead>
                        <TableHead>Created</TableHead>
                        <TableHead>Error</TableHead>
                        <TableHead className="w-20"/>
                    </TableRow>
                </TableHeader>
                <TableBody>
                    {isLoading ? (
                        Array.from({length: 5}).map((_, i) => (
                            <TableRow key={i}>
                                {Array.from({length: 7}).map((_, j) => (
                                    <TableCell key={j}><Skeleton className="h-4 w-full"/></TableCell>
                                ))}
                            </TableRow>
                        ))
                    ) : jobs?.length === 0 ? (
                        <TableRow>
                            <TableCell colSpan={7} className="text-center text-muted-foreground py-8">
                                No jobs found
                            </TableCell>
                        </TableRow>
                    ) : (
                        jobs?.map((job) => (
                            <TableRow key={job.id}>
                                <TableCell className="font-mono text-xs">{job.job_type}</TableCell>
                                <TableCell className="font-mono text-xs">{job.owner_username}</TableCell>
                                <TableCell><JobStatusBadge status={job.status}/></TableCell>
                                <TableCell className="text-sm text-muted-foreground">
                                    {job.retry_count}/{job.max_retries}
                                </TableCell>
                                <TableCell className="text-sm text-muted-foreground">
                                    {formatRelative(job.created_at)}
                                </TableCell>
                                <TableCell className="max-w-xs truncate text-xs text-muted-foreground" title={job.error_message ?? undefined}>
                                    {job.error_message ?? '—'}
                                </TableCell>
                                <TableCell>
                                    <JobActionsCell job={job}/>
                                </TableCell>
                            </TableRow>
                        ))
                    )}
                </TableBody>
            </Table>
        </div>
    )
}

function FilteredJobsView() {
    const [status, setStatus] = useState<JobStatus | 'all'>('all')
    const [type, setType] = useState<JobType | 'all'>('all')

    const params = {
        ...(status !== 'all' && {status}),
        ...(type !== 'all' && {type}),
        limit: 50,
    }

    const {data, isLoading} = useAdminJobs(params)

    return (
        <div className="space-y-3">
            <div className="flex gap-2">
                <Select value={status} onValueChange={(v) => setStatus(v as JobStatus | 'all')}>
                    <SelectTrigger className="w-40">
                        <SelectValue placeholder="Status"/>
                    </SelectTrigger>
                    <SelectContent>
                        <SelectItem value="all">All statuses</SelectItem>
                        <SelectItem value="pending">Pending</SelectItem>
                        <SelectItem value="processing">Processing</SelectItem>
                        <SelectItem value="completed">Completed</SelectItem>
                        <SelectItem value="failed">Failed</SelectItem>
                    </SelectContent>
                </Select>
                <Select value={type} onValueChange={(v) => setType(v as JobType | 'all')}>
                    <SelectTrigger className="w-48">
                        <SelectValue placeholder="Type"/>
                    </SelectTrigger>
                    <SelectContent>
                        <SelectItem value="all">All types</SelectItem>
                        <SelectItem value="gen_thumbnail">gen_thumbnail</SelectItem>
                        <SelectItem value="edit_picture">edit_picture</SelectItem>
                        <SelectItem value="ml_analyze">ml_analyze</SelectItem>
                    </SelectContent>
                </Select>
            </div>
            <JobsTable jobs={data} isLoading={isLoading}/>
        </div>
    )
}

function StaleJobsView() {
    const {data, isLoading} = useStaleJobs()

    return (
        <div className="space-y-3">
            {!isLoading && data && data.length > 0 && (
                <div className="flex items-center gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-sm text-amber-500">
                    <AlertTriangle className="h-4 w-4 shrink-0"/>
                    {data.length} job{data.length !== 1 ? 's' : ''} stuck in processing beyond the timeout
                </div>
            )}
            <JobsTable jobs={data} isLoading={isLoading}/>
        </div>
    )
}

/** Bulk thumbnail / content-hash regeneration (feature 11). */
function RegenPanel() {
    const [reextract, setReextract] = useState(false)
    const {client} = useAdminClient()
    const regen = useMutation({
        mutationFn: (body: { scope: 'missing' | 'all'; reextract_exif?: boolean }) => regenerateThumbnails(client, body),
        onSuccess: (r) => toast.success(`Enqueued ${r.enqueued} thumbnail job${r.enqueued !== 1 ? 's' : ''}`),
        onError: (e: unknown) => toast.error('Could not enqueue', {description: apiErrorMessage(e)}),
    })
    return (
        <div className="space-y-3 rounded-md border border-border p-4">
            <div>
                <h3 className="text-sm font-medium">Thumbnail &amp; content-hash regeneration</h3>
                <p className="text-xs text-muted-foreground">
                    Re-runs <code>gen_thumbnail</code> (which also computes the content hash). “Missing” covers owned
                    pictures with a thumbnailable type, no thumbnail, older than 30&nbsp;min; “All” re-runs the whole
                    owned library. Pictures with an in-flight job are skipped.
                </p>
            </div>
            <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                    type="checkbox"
                    checked={reextract}
                    onChange={(e) => setReextract(e.target.checked)}
                />
                Also re-extract EXIF from the file (otherwise stored EXIF is kept)
            </label>
            <div className="flex flex-wrap gap-2">
                <Button
                    variant="outline"
                    size="sm"
                    className="gap-1.5"
                    disabled={regen.isPending}
                    onClick={() => regen.mutate({scope: 'missing', reextract_exif: reextract})}
                >
                    {regen.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <RefreshCw className="h-3.5 w-3.5"/>}
                    Regenerate missing
                </Button>
                <ConfirmDialog
                    trigger={
                        <Button variant="outline" size="sm" className="gap-1.5" disabled={regen.isPending}>
                            <RefreshCw className="h-3.5 w-3.5"/> Recompute all
                        </Button>
                    }
                    title="Recompute all thumbnails?"
                    description="This enqueues a gen_thumbnail job for every owned picture (up to 100000). Use it when content hashes need to be (re)computed library-wide."
                    confirmLabel="Recompute all"
                    onConfirm={() => regen.mutate({scope: 'all', reextract_exif: reextract})}
                />
            </div>
        </div>
    )
}

const RECHECK_SCOPES: Record<RecheckScope, string> = {
    synced: 'In-sync pictures — after the extractor learns a new field',
    mime: 'Unsupported types — after a format allowlist bump',
    file: 'Unreadable files — after an engine upgrade',
    failed: 'Failed extractions — after a tool outage',
}

/** Background EXIF re-read sweep (feature 33 §8, `synced` feature 36 §5). */
function RecheckExifPanel() {
    const [scope, setScope] = useState<RecheckScope>('synced')
    const {client} = useAdminClient()
    const recheck = useMutation({
        mutationFn: () => recheckExif(client, scope),
        onSuccess: () => toast.success('EXIF recheck started', {description: 'It runs in the background, in batches.'}),
        onError: (e: unknown) => toast.error('Could not start the recheck', {description: apiErrorMessage(e)}),
    })
    return (
        <div className="space-y-3 rounded-md border border-border p-4">
            <div>
                <h3 className="text-sm font-medium">Re-read EXIF from files</h3>
                <p className="text-xs text-muted-foreground">
                    Re-extracts metadata from the stored originals. Pictures with an edit not yet written to the file
                    are skipped, those listed below included, so no edit is lost, and pictures that already have thumbnails keep them.
                </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
                <Select value={scope} onValueChange={(v) => setScope(v as RecheckScope)}>
                    <SelectTrigger className="w-96 max-w-full">
                        <SelectValue/>
                    </SelectTrigger>
                    <SelectContent>
                        {Object.entries(RECHECK_SCOPES).map(([value, label]) => (
                            <SelectItem key={value} value={value}>{label}</SelectItem>
                        ))}
                    </SelectContent>
                </Select>
                <ConfirmDialog
                    trigger={
                        <Button variant="outline" size="sm" className="gap-1.5" disabled={recheck.isPending}>
                            {recheck.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <FileSearch className="h-3.5 w-3.5"/>}
                            Re-read EXIF
                        </Button>
                    }
                    title="Re-read EXIF from files?"
                    description="This enqueues a metadata extraction for every matching picture. It can cover the whole library and runs in the background."
                    confirmLabel="Start"
                    onConfirm={() => recheck.mutate()}
                />
            </div>
        </div>
    )
}

const UNWRITTEN_PAGE = 50

/** Pictures marked in sync whose file lacks an edit (feature 31 §3.5). */
function UnwrittenEditsPanel() {
    const [offset, setOffset] = useState(0)
    const {client} = useAdminClient()
    const queryClient = useQueryClient()
    const {data, error, isFetching} = useUnwrittenEdits({limit: UNWRITTEN_PAGE, offset})
    const write = useMutation({
        mutationFn: () => writeUnwrittenEdits(client),
        onSuccess: (r) => {
            toast.success(`${countPictures(r.queued)} queued`, {description: 'The files are written in the background.'})
            setOffset(0)
            void queryClient.invalidateQueries({queryKey: queryKeys.adminUnwrittenEdits()})
        },
        onError: (e: unknown) => toast.error('Could not write the edits', {description: apiErrorMessage(e)}),
    })
    const total = data?.total ?? 0
    return (
        <div className="space-y-3 rounded-md border border-border p-4">
            <div>
                <h3 className="text-sm font-medium">Edits that never reached the photo file</h3>
                <p className="text-xs text-muted-foreground">
                    These pictures are marked as in sync, but their file lacks a change made in the library, such as a
                    corrected date or place. The library shows the right values; the file, and so a download, does not.
                </p>
            </div>
            {error ? (
                <p className="text-sm text-destructive">{apiErrorMessage(error)}</p>
            ) : !data ? (
                <Skeleton className="h-4 w-48"/>
            ) : total === 0 ? (
                <p className="text-sm text-muted-foreground">None: every edit is in its file.</p>
            ) : (
                <>
                    <div className="flex flex-wrap items-center gap-3">
                        <span className="text-sm font-medium">{countPictures(total)}</span>
                        <ConfirmDialog
                            trigger={
                                <Button variant="outline" size="sm" className="gap-1.5" disabled={write.isPending}>
                                    {write.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <FilePen className="h-3.5 w-3.5"/>}
                                    Write to the files
                                </Button>
                            }
                            title={`Write the edits of ${countPictures(total)}?`}
                            description="The library's metadata replaces that of each file, for every user, in the background. Where a file format cannot hold a value, its owner sees a write error on the picture."
                            confirmLabel="Write to the files"
                            onConfirm={() => write.mutate()}
                        />
                    </div>
                    <div className="max-h-96 overflow-y-auto rounded-md border">
                        <Table>
                            <TableHeader>
                                <TableRow>
                                    <TableHead>Owner</TableHead>
                                    <TableHead>Not in the file</TableHead>
                                    <TableHead>Type</TableHead>
                                    <TableHead>Picture ID</TableHead>
                                </TableRow>
                            </TableHeader>
                            <TableBody>
                                {data.pictures.map((p) => (
                                    <TableRow key={p.picture_id}>
                                        <TableCell className="font-mono text-xs">{p.owner_username}</TableCell>
                                        <TableCell className="min-w-40 text-xs">{p.fields.map((f) => f === 'gps_accuracy_m' ? 'GPS accuracy' : fieldLabel(f)).join(', ')}</TableCell>
                                        <TableCell className="text-xs text-muted-foreground">{p.mime_type ?? '—'}</TableCell>
                                        <TableCell className="whitespace-nowrap font-mono text-xs text-muted-foreground">{p.picture_id}</TableCell>
                                    </TableRow>
                                ))}
                            </TableBody>
                        </Table>
                    </div>
                    {(offset > 0 || total > UNWRITTEN_PAGE) && (
                        <div className="flex items-center gap-2 text-xs text-muted-foreground">
                            <Button variant="outline" size="sm" disabled={offset === 0 || isFetching}
                                    onClick={() => setOffset(offset - UNWRITTEN_PAGE)}>Previous</Button>
                            <Button variant="outline" size="sm" disabled={offset + UNWRITTEN_PAGE >= total || isFetching}
                                    onClick={() => setOffset(offset + UNWRITTEN_PAGE)}>Next</Button>
                            <span className="tabular-nums">
                                {Math.min(offset + 1, total)}–{Math.min(offset + UNWRITTEN_PAGE, total)} of {total}
                            </span>
                        </div>
                    )}
                </>
            )}
        </div>
    )
}

const countPictures = (n: number) => `${n} picture${n !== 1 ? 's' : ''}`

/** ML analysis retry and full re-analysis (feature 40 §5.3). */
function MlAnalysisPanel() {
    const {client} = useAdminClient()
    const retry = useMutation({
        mutationFn: () => retryMl(client),
        onSuccess: (r) => toast.success(`${r.reset} picture${r.reset !== 1 ? 's' : ''} queued for analysis`),
        onError: (e: unknown) => toast.error('Could not retry the analyses', {description: apiErrorMessage(e)}),
    })
    const all = useMutation({
        mutationFn: () => reanalyzeMl(client),
        onSuccess: (r) => toast.success(`${r.flagged} analys${r.flagged !== 1 ? 'es' : 'is'} queued for re-analysis`),
        onError: (e: unknown) => toast.error('Could not start the re-analysis', {description: apiErrorMessage(e)}),
    })
    const busy = retry.isPending || all.isPending
    return (
        <div className="space-y-3 rounded-md border border-border p-4">
            <div>
                <h3 className="text-sm font-medium">ML analysis</h3>
                <p className="text-xs text-muted-foreground">
                    “Retry failed” sets failed pictures back to pending; the ML drain re-enqueues
                    <code> ml_analyze</code> for them. Unsupported pictures are picked up on their own once they get a
                    thumbnail (regenerate thumbnails above).
                    “Re-analyse all” re-runs every analysis: each stays in use until its replacement lands, and face
                    corrections move to the matching new face.
                </p>
            </div>
            <div className="flex flex-wrap gap-2">
                <Button variant="outline" size="sm" className="gap-1.5" disabled={busy} onClick={() => retry.mutate()}>
                    {retry.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <Sparkles className="h-3.5 w-3.5"/>}
                    Retry failed
                </Button>
                <ConfirmDialog
                    trigger={
                        <Button variant="outline" size="sm" className="gap-1.5" disabled={busy}>
                            {all.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <RefreshCw className="h-3.5 w-3.5"/>}
                            Re-analyse all
                        </Button>
                    }
                    title="Re-analyse every picture?"
                    description="Every analysed picture runs through the ML models again, in the background. This is heavy and can take hours on a large library. A face pin, hold or “not a person” flag with no matching face in the new analysis is dropped."
                    confirmLabel="Re-analyse all"
                    onConfirm={() => all.mutate()}
                />
            </div>
        </div>
    )
}

export function JobsTab() {
    return (
        <div className="space-y-4">
            <RegenPanel/>
            <RecheckExifPanel/>
            <UnwrittenEditsPanel/>
            <IncompleteScanPanel/>
            <MlAnalysisPanel/>
            <Tabs defaultValue="all">
                <TabsList>
                    <TabsTrigger value="all">All jobs</TabsTrigger>
                    <TabsTrigger value="stale">Stale / stuck</TabsTrigger>
                </TabsList>
                <TabsContent value="all" className="mt-4">
                    <FilteredJobsView/>
                </TabsContent>
                <TabsContent value="stale" className="mt-4">
                    <StaleJobsView/>
                </TabsContent>
            </Tabs>
        </div>
    )
}
