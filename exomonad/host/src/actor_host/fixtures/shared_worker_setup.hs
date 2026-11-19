import qualified Tidepool.Agent.Contract as A
import qualified Tidepool.Agent.Reply as Reply
import Tidepool.Actors.Exomonad
import Tidepool.Effects.Core (AskUser, Console)

Right sharedWorker <- spawnSubagent (FreshCtx "Answer only when asked.") SameDir ((defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies, AskUser, Console])) { spawnLabel = Just "shared-worker", spawnLifetime = ActorOwned })
Right relay <- spawnSubagent (FreshCtx "Issue a request to the supplied worker.") SameDir ((defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies, Console])) { spawnLabel = Just "shared-relay", spawnLifetime = ActorOwned })
let originalInput = 40 :: Int
Right original <- request @Int sharedWorker originalInput defaultRequestOptions
Right relayRun <- request @Int relay (sharedWorker, original) defaultRequestOptions
display (Reply.requestIdNumber (Reply.requestId original))
