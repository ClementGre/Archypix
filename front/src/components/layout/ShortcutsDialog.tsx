import {Fragment} from 'react'
import {Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {keyNames, SHORTCUT_GROUPS} from '@/lib/shortcuts'

/** One combination: keys pressed together or, for `g p`, one after the other. */
function Keys({combo}: { combo: string }) {
    return (
        <span className="flex items-center gap-0.5">
            {keyNames(combo).map((k, i) => (
                <kbd key={i} className="min-w-5 rounded border bg-muted px-1 py-0.5 text-center font-sans text-[11px] leading-none">{k}</kbd>
            ))}
        </span>
    )
}

export function ShortcutsDialog({open, onOpenChange}: { open: boolean; onOpenChange: (open: boolean) => void }) {
    return (
        <Dialog open={open} onOpenChange={onOpenChange}>
            <DialogContent className="max-w-3xl">
                <DialogHeader>
                    <DialogTitle>Keyboard shortcuts</DialogTitle>
                    <DialogDescription>They rest while you type or while a dialog is open.</DialogDescription>
                </DialogHeader>
                <div className="gap-8 sm:columns-2">
                    {SHORTCUT_GROUPS.map(({title, rows}) => (
                        <section key={title} className="mb-5 text-sm">
                            <h3 className="mb-1 break-after-avoid text-xs font-medium text-muted-foreground">{title}</h3>
                            <dl>
                                {rows.map(({label, keys}) => (
                                    <div key={label} className="flex break-inside-avoid items-center justify-between gap-3 py-1">
                                        <dt>{label}</dt>
                                        <dd className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
                                            {keys.map((k, i) => <Fragment key={k}>{i > 0 && '/'}<Keys combo={k}/></Fragment>)}
                                        </dd>
                                    </div>
                                ))}
                            </dl>
                        </section>
                    ))}
                </div>
            </DialogContent>
        </Dialog>
    )
}
