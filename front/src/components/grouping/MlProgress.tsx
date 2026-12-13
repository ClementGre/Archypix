// "N pictures waiting to be processed" (feature 40 §17), from `/ml/status`.

import {Link} from 'react-router-dom'
import {ScanSearch} from 'lucide-react'
import {useMlStatus} from '@/hooks/useGrouping'

/** The status-bar chip: shown only while pictures wait for analysis. */
export function MlStatusChip() {
    const {data} = useMlStatus()
    if (!data?.pending) return null
    return (
        <Link to="/models" className="hidden items-center gap-1 transition-colors hover:text-foreground sm:flex"
              title={`${data.pending} pictures waiting to be processed`}>
            <ScanSearch className="h-3 w-3"/>
            <span className="tabular-nums">{data.pending}</span> processing
        </Link>
    )
}

/** The models page line: progress plus what will never be analysed. */
export function MlProgress() {
    const {data} = useMlStatus()
    if (!data) return null
    const total = data.pending + data.analyzed + data.unsupported + data.failed
    if (!total) return null
    const pct = Math.round((data.analyzed / Math.max(1, total - data.unsupported)) * 100)
    return (
        <div className="space-y-1 rounded-lg border p-3 text-xs text-muted-foreground">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <span className="flex items-center gap-1 text-foreground">
                    <ScanSearch className="h-3.5 w-3.5"/>
                    {data.pending ? `${data.pending.toLocaleString()} pictures waiting to be processed` : 'Every picture is processed'}
                </span>
                <span className="tabular-nums">{data.analyzed.toLocaleString()} processed</span>
                {data.unsupported > 0 && <span className="tabular-nums">{data.unsupported.toLocaleString()} unsupported</span>}
                {data.failed > 0 && <span className="tabular-nums text-red-500">{data.failed.toLocaleString()} failed</span>}
            </div>
            {data.pending > 0 && (
                <div className="h-1 overflow-hidden rounded-full bg-muted">
                    <div className="h-full bg-primary transition-[width]" style={{width: `${pct}%`}}/>
                </div>
            )}
        </div>
    )
}
