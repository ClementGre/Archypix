import {useState} from 'react'
import {Check, Copy, Eye, EyeOff} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {copyText} from '@/lib/utils'

/** A read-only value with a copy button; with `onShownChange` it is a secret, masked until shown. */
export function CopyField({id, label, value, shown = true, onShownChange}: {
    id: string
    label: string
    value: string
    shown?: boolean
    onShownChange?: (shown: boolean) => void
}) {
    const [copied, setCopied] = useState(false)
    const copy = async () => {
        if (!(await copyText(value))) return toast.error('Could not copy to clipboard')
        setCopied(true)
        setTimeout(() => setCopied(false), 1500)
    }
    const toggle = shown ? `Hide ${label.toLowerCase()}` : `Show ${label.toLowerCase()}`
    const copyLabel = `Copy ${label.toLowerCase()}`
    return (
        <div className="space-y-1.5">
            <Label htmlFor={id}>{label}</Label>
            <div className="flex gap-2">
                <Input id={id} readOnly type={shown ? 'text' : 'password'} value={value} className="font-mono text-xs"/>
                {onShownChange && (
                    <Button variant="outline" size="icon" className="shrink-0" onClick={() => onShownChange(!shown)}
                            aria-label={toggle} title={toggle}>
                        {shown ? <EyeOff className="h-4 w-4"/> : <Eye className="h-4 w-4"/>}
                    </Button>
                )}
                <Button variant="outline" size="icon" className="shrink-0" onClick={() => void copy()} aria-label={copyLabel} title={copyLabel}>
                    {copied ? <Check className="h-4 w-4"/> : <Copy className="h-4 w-4"/>}
                </Button>
            </div>
        </div>
    )
}
