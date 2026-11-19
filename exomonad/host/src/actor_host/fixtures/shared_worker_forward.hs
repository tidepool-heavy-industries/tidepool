import qualified Tidepool.Agent.Reply as Reply
import Tidepool.Actors.Exomonad
let (target, foreignRequest) = sessionInput :: (AgentRef, Reply.Request Int)
Right forwarded <- request @Int target (90 :: Int) defaultRequestOptions
display (Reply.requestIdNumber (Reply.requestId forwarded))
