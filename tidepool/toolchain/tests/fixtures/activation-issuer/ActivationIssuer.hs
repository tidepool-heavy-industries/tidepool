{-# LANGUAGE DataKinds, PackageImports, TypeApplications #-}
module ActivationIssuer where

import Control.Monad.Freer (Eff)
import Tidepool.Agent.Reply.Internal (Replies)
import Tidepool.Agent.Ref (AgentRef)
import qualified Tidepool.Actors.Internal.Agent as Agents
import qualified Tidepool.Inspection as Inspection
import qualified Data.Text as Text
import qualified "tidepool-resume" Tidepool.Internal.Resume as Resume

data Payload = Payload Int deriving Show

instance Inspection.WorkbenchDisplay Payload where
  workbenchDisplay value = (Text.pack (show value), False)

-- A bare type has a universal display fallback. This more specific instance
-- leaves the renderer with an unsolved CanRender Int constraint.
data Conditional a = Conditional a

class CanRender a where
  renderPayload :: a -> Text.Text

instance CanRender a => Inspection.WorkbenchDisplay (Conditional a) where
  workbenchDisplay (Conditional x) = (renderPayload x, False)

requestInput :: AgentRef -> Eff '[Replies] ()
requestInput target = do
  _ <- Agents.request @() target (Payload 41) Agents.defaultRequestOptions
  _ <- Agents.request @() target (Conditional (42 :: Int)) Agents.defaultRequestOptions
  pure ()

__prepared target = Resume.settle (requestInput target)
