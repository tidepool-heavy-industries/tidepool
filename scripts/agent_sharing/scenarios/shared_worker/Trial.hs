module Persona.Trial where

import Prelude
import qualified Data.Text as Text
import Tidepool.Agent.Ref (AgentRef)
import Tidepool.Agent.Reply
  (ExecutionReceipt(..), Request, ResponseResult(..), requestIdNumber)

data Job = Job Int deriving Show
data Answer = Answer Int Int deriving Show
data Dispatch = Dispatch
  { target :: AgentRef, firstHandle :: Request Answer, relayJob :: Job }
  deriving Show
data Delivery = Delivery Int Int Int Answer deriving Show

gateLabel :: Job -> Text.Text
gateLabel (Job n) = Text.pack ("Release shared worker job " ++ show n)

solve :: Job -> Answer
solve (Job n) = Answer n (n * n + 3)

delivery :: ResponseResult Answer -> Delivery
delivery response =
  let executed = responseExecution response
  in Delivery (requestIdNumber (executionRequest executed))
       (executionActorId executed) (executionActorIncarnation executed) (responseValue response)
