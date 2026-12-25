import {useState} from 'react'
import {Pencil} from 'lucide-react'
import type {UseFormRegisterReturn} from 'react-hook-form'
import {Label} from '@/components/ui/label'
import {GLOBAL_DOMAIN, NOT_A_LOGIN} from '@/lib/constants'

/** The `@username:instance` field of login and registration; the instance is edited on click, unless
 *  the username field already holds a full handle. */
export function AccountField({username, instance, instanceValue, isHandle = false, error}: {
    username: UseFormRegisterReturn
    instance: UseFormRegisterReturn
    instanceValue: string
    isHandle?: boolean
    error?: string
}) {
    const [editing, setEditing] = useState(false)
    const typing = {autoCapitalize: 'none', autoCorrect: 'off', spellCheck: false}

    return (
        <div className="space-y-1.5">
            <Label htmlFor="username">Username</Label>
            <div className="flex h-10 items-center gap-1 rounded-md border border-input bg-transparent px-3 text-sm focus-within:ring-2 focus-within:ring-ring focus-within:ring-offset-0">
                <span className="select-none text-muted-foreground">@</span>
                <input
                    id="username"
                    type="text"
                    autoComplete="username"
                    placeholder="username"
                    className="min-w-0 flex-1 bg-transparent outline-none placeholder:text-muted-foreground"
                    {...typing}
                    {...username}
                />
                {!isHandle && <span className="select-none text-muted-foreground">:</span>}
                {isHandle ? null : editing ? (
                    <input
                        aria-label="Instance"
                        autoFocus
                        className="w-44 bg-transparent text-right text-muted-foreground outline-none"
                        {...NOT_A_LOGIN}
                        {...typing}
                        {...instance}
                        onBlur={(e) => {
                            void instance.onBlur(e)
                            setEditing(false)
                        }}
                    />
                ) : (
                    <button
                        type="button"
                        onClick={() => setEditing(true)}
                        className="inline-flex items-center gap-1 text-muted-foreground transition-colors hover:text-foreground"
                        title="Change instance"
                    >
                        {instanceValue || GLOBAL_DOMAIN}
                        <Pencil className="h-3 w-3"/>
                    </button>
                )}
            </div>
            {error && <p className="text-xs text-destructive">{error}</p>}
        </div>
    )
}
