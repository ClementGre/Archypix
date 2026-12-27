import type {ComponentType, ReactNode} from 'react'
import {Loader2} from 'lucide-react'
import {useSaveShortcut} from '@/hooks/useShortcuts'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {RadioGroup, RadioGroupItem} from '@/components/ui/radio-group'
import {cn} from '@/lib/utils'

export function SettingsSection({icon: Icon, title, className, children}: {
    icon: ComponentType<{ className?: string }>
    title: ReactNode
    className?: string
    children: ReactNode
}) {
    return (
        <section className="space-y-4">
            <h2 className="flex items-center gap-2 border-b pb-2 text-base font-semibold"><Icon className="h-4 w-4 text-muted-foreground"/>{title}</h2>
            <div className={cn('space-y-6', className)}>{children}</div>
        </section>
    )
}

/** A label + description per option, stacked. */
export function OptionRadio<T extends string>({value, onChange, options, idPrefix}: {
    value: T
    onChange: (v: T) => void
    options: { value: T; label: string; description: string }[]
    idPrefix: string
}) {
    return (
        <RadioGroup value={value} onValueChange={(v) => onChange(v as T)}>
            {options.map((opt) => (
                <div key={opt.value} className="flex items-start gap-3">
                    <RadioGroupItem value={opt.value} id={`${idPrefix}-${opt.value}`} className="mt-0.5"/>
                    <div>
                        <Label htmlFor={`${idPrefix}-${opt.value}`} className="font-medium">{opt.label}</Label>
                        <p className="text-xs text-muted-foreground">{opt.description}</p>
                    </div>
                </div>
            ))}
        </RadioGroup>
    )
}

export function SaveBar({dirty, busy, onSave, onDiscard}: {
    dirty: boolean
    busy: boolean
    onSave: () => void
    onDiscard: () => void
}) {
    useSaveShortcut(onSave, dirty && !busy)
    return (
        <div className="flex items-center gap-2">
            <Button onClick={onSave} disabled={!dirty || busy}>
                {busy && <Loader2 className="mr-2 h-4 w-4 animate-spin"/>}
                Save changes
            </Button>
            {dirty && <Button variant="ghost" onClick={onDiscard} disabled={busy}>Discard</Button>}
        </div>
    )
}
