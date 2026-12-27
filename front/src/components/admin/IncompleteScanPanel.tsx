import {FileSearch, Loader2, Square} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Skeleton} from '@/components/ui/skeleton'
import {Table, TableBody, TableCell, TableHead, TableHeader, TableRow} from '@/components/ui/table'
import {ProgressBar} from '@/components/common/ProgressBar'
import {useIncompleteScan, useIncompleteScanControl} from '@/hooks/useAdmin'
import type {IncompleteScan} from '@/api/admin'
import {apiErrorMessage} from '@/api/client'
import {TERMS} from '@/lib/terms'
import {formatDateTime} from '@/lib/utils'

const START_LABEL = {none: 'Start scan', stopped: 'Resume scan', finished: 'Scan again'}

function ScanProgress({scan, users}: { scan: NonNullable<IncompleteScan['scan']>; users: IncompleteScan['users'] }) {
    const ended = scan.status === 'finished'
    // Photos the scan visited without a verdict still count as unchecked.
    const unchecked = users.reduce((n, u) => n + u.unchecked, 0)
    const left = Math.max(0, unchecked - scan.undecided - scan.failed)
    const counts: [string, number][] = [
        ['Checked', scan.checked],
        [TERMS.possiblyIncomplete, scan.incomplete],
        ['Could not tell', scan.undecided],
        ['Could not be read', scan.failed],
    ]
    return (
        <div className="space-y-2">
            <p className="text-sm">
                {ended
                    ? `Finished ${formatDateTime(scan.finished_at)}`
                    : `${scan.status === 'running' ? 'Running' : 'Stopped'}, about ${left.toLocaleString()} left`}
            </p>
            {!ended && <ProgressBar pct={(100 * scan.checked) / Math.max(1, scan.checked + left)}/>}
            <dl className="flex flex-wrap gap-x-6 gap-y-1 text-xs">
                {counts.map(([label, n]) => (
                    <div key={label} className="flex gap-1.5">
                        <dt className="text-muted-foreground">{label}</dt>
                        <dd className="font-medium tabular-nums">{n.toLocaleString()}</dd>
                    </div>
                ))}
            </dl>
        </div>
    )
}

/** Scan of the originals stored before the check existed (feature 45 §3). */
export function IncompleteScanPanel() {
    const {data, error} = useIncompleteScan()
    const control = useIncompleteScanControl()
    const running = data?.scan?.status === 'running'
    const action = running ? 'stop' : 'start'
    const Icon = running ? Square : FileSearch
    const users = data?.users.filter((u) => u.incomplete > 0 || u.unchecked > 0) ?? []
    return (
        <div className="space-y-3 rounded-md border border-border p-4">
            <div>
                <h3 className="text-sm font-medium">Possibly incomplete photos</h3>
                <p className="text-xs text-muted-foreground">
                    Looks for JPEG photos whose end is missing, for instance after an interrupted copy. New photos are
                    checked as they arrive; this scan covers the older ones, in the background. It only reads the files
                    and changes none. Owners see a mark on their photos and can filter on it.
                </p>
            </div>
            {!data ? (
                error ? <p className="text-sm text-destructive">{apiErrorMessage(error)}</p> : <Skeleton className="h-4 w-48"/>
            ) : (
                <>
                    {data.scan && <ScanProgress scan={data.scan} users={users}/>}
                    <Button
                        variant="outline"
                        size="sm"
                        className="gap-1.5"
                        disabled={control.isPending}
                        onClick={() => control.mutate(action, {
                            onError: (e) => toast.error(`Could not ${action} the scan`, {description: apiErrorMessage(e)}),
                        })}
                    >
                        {control.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <Icon className="h-3.5 w-3.5"/>}
                        {data.scan?.status === 'running' ? 'Stop' : START_LABEL[data.scan?.status ?? 'none']}
                    </Button>
                    {users.length > 0 && (
                        <>
                            <p className="text-xs text-muted-foreground">
                                Unchecked photos are not scanned yet, or could not be judged or read.
                            </p>
                            <div className="max-h-96 overflow-y-auto rounded-md border">
                                <Table>
                                    <TableHeader>
                                        <TableRow>
                                            <TableHead>User</TableHead>
                                            <TableHead>{TERMS.possiblyIncomplete}</TableHead>
                                            <TableHead>Unchecked</TableHead>
                                        </TableRow>
                                    </TableHeader>
                                    <TableBody>
                                        {users.map((u) => (
                                            <TableRow key={u.user_id}>
                                                <TableCell className="font-mono text-xs">{u.username}</TableCell>
                                                <TableCell className="text-xs tabular-nums">{u.incomplete.toLocaleString()}</TableCell>
                                                <TableCell className="text-xs tabular-nums">{u.unchecked.toLocaleString()}</TableCell>
                                            </TableRow>
                                        ))}
                                    </TableBody>
                                </Table>
                            </div>
                        </>
                    )}
                </>
            )}
        </div>
    )
}
