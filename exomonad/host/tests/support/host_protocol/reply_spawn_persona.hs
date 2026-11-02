import qualified Persona.Spec as ReplySpec
import qualified Tidepool.Actors.Exomonad as ReplyActors
Right publicReplyChild <- spawnSubagent
  (FreshCtx "Execute only the scripted public reply request.") SameDir
  ((defaultSpawnOptions currentModel (ReplySpec.agentSpec @ReplySpec.PersonaEffects))
    { spawnLabel = Just "public-reply-persona", spawnLifetime = ActorOwned
    , spawnInstructions = Just "Execute only the scripted public reply request." })
Right publicReplyRequest <- request @Text @Text publicReplyChild
  "public-reply-child-input" defaultRequestOptions
