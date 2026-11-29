import {Link} from 'react-router-dom'
import {Skeleton} from '@/components/ui/skeleton'
import {useFacesEnabled, usePeopleModel} from '@/hooks/useGrouping'
import {useSettings} from '@/hooks/useSettings'
import {apiErrorMessage} from '@/api/client'
import {ModelView} from './ModelPage'

/** `/people` (feature 40 §16): the people model's page, the model created on first visit. */
export default function PeoplePage() {
    const {isLoading: settingsLoading} = useSettings()
    const faces = useFacesEnabled()
    const {data: model, error} = usePeopleModel()

    if (!settingsLoading && !faces) {
        return (
            <p className="p-5 text-sm text-muted-foreground">
                Face recognition is off for your account. Turn it on in your <Link to="/settings" className="underline">profile</Link>.
            </p>
        )
    }
    if (error) return <p className="p-5 text-sm text-destructive">{apiErrorMessage(error)}</p>
    if (!model) return <div className="space-y-2 p-5"><Skeleton className="h-8 w-64"/><Skeleton className="h-40 w-full"/></div>
    return <ModelView id={model.id}/>
}
