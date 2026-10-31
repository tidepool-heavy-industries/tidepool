{-# LANGUAGE TypeApplications #-}
import Data.Text (Text)
import qualified Data.Text as T
import Tidepool.Inspection (display)
import Tidepool.Actors.Exomonad (SpawnContext(..), Workspace(..), spawnSubagent, defaultSpawnOptions, requestWithProgress, defaultRequestOptions, await, settlement)
import qualified Persona.Spec as Spec
Right replyChild <- spawnSubagent (FreshCtx "Return the requested Text exactly once through respond.") SameDir (defaultSpawnOptions currentModel (Spec.helperSpec @Spec.HelperEffects))
Right (replyRequest, replyProgress) <- requestWithProgress @Text @Text replyChild ("Return terminal-prefix-ok." :: Text) defaultRequestOptions
replySettlement <- await (settlement replyRequest)
display (show replySettlement)
display (case replySettlement of { Right (Right answer) -> T.strip answer == ("terminal-prefix-ok" :: Text); _ -> False })
