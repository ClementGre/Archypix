import type {ButtonHTMLAttributes, MouseEvent, ReactNode} from 'react'
import {Check, Loader2} from 'lucide-react'
import {toast} from 'sonner'
import {useEditFace} from '@/hooks/useGrouping'
import {apiErrorMessage} from '@/api/client'
import {groupName} from '@/lib/models'
import type {ModelGroup} from '@/lib/types'

/** "Alice? ✓": puts the likely person on a face in one click. */
export function AcceptPerson({pictureId, faceId, person, children, ...props}: ButtonHTMLAttributes<HTMLButtonElement> & {
    pictureId: string
    faceId: string
    person: ModelGroup
    /** Shown before the name. */
    children?: ReactNode
}) {
    const edit = useEditFace()
    const accept = (e: MouseEvent) => {
        e.stopPropagation()
        edit.mutate({pictureId, faceId, person: person.id}, {onError: (err) => toast.error(apiErrorMessage(err))})
    }
    const Icon = edit.isPending ? Loader2 : Check
    return (
        <button type="button" {...props} onClick={accept} disabled={edit.isPending}
                title={`Yes, this is ${groupName(person)}`} aria-label={`Yes, this is ${groupName(person)}`}>
            {children}
            <span className="truncate">{groupName(person)}?</span>
            <Icon className={edit.isPending ? 'h-3.5 w-3.5 shrink-0 animate-spin' : 'h-3.5 w-3.5 shrink-0'}/>
        </button>
    )
}
