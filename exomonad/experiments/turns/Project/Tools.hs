{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeOperators #-}

-- Leads, reviewers and recursive workers share one context-ordered notebook
-- per actor. The field selects the public name independently of scheduling.
module Project.Tools (WorkspaceTools (..), tools) where

import qualified Browse
import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import GHC.Generics (Generic)
import Tidepool.Agent.Watch (Watches)
import Tidepool.Agent.Contract
  ( AsServerT, HaskellCell, haskellSync, haskellTools, KnownToolEffects, ConcurrentEffects
  , type (:-), Sync, Call, ReloadInput, ReloadError, ReloadOutcome, standardReload, presentWith, syncTool, raiseContextOrdered )
import Tidepool.Effects.Core (BoundWorktree, Commands, Console, Jev, Reflect, ResultReference)
import Tidepool.Agent.Reply (Replies)
import qualified Tidepool.Command.Tools as Command
import qualified Project.Shell as Shell
import qualified Project.ReviewTools as ReviewTools

data WorkspaceTools effects mode = WorkspaceTools
  { haskell :: mode :- Sync (HaskellCell effects)
  , shell :: Command.ShellTools mode
  , review :: ReviewTools.ReviewTools mode
  , browse :: mode :- Sync (Call Browse.Input (Either Text Browse.Page))
  , recall_page :: mode :- Sync (Call ResultReference (Either Text Text))
  , reload :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  }
  deriving (Generic)

tools ::
  ( KnownToolEffects effects, ConcurrentEffects effects
  , Member Commands effects, Member Watches effects, Member Console effects, Member Jev effects, Member Reflect effects
  , Member Replies effects, Member BoundWorktree effects
  ) =>
  WorkspaceTools effects (AsServerT (Eff effects))
tools = WorkspaceTools
  { haskell = haskellSync haskellTools
  , shell = Shell.tools
  , review = ReviewTools.tools
  , reload = standardReload
  , browse = presentWith (either id Browse.browseText) $ syncTool
      "Read numbered source lines (1-based, inclusive). Prefer this for reading files. Reuse a slot to put away its previous page. Use different slots to compare pages. Use recall_page with the reference in the old page marker for historical contents."
      Browse.readPage
  , recall_page = presentWith (either id id) $ syncTool
      "Read a historical browse result. Pass the exact reference object from a superseded page marker. For current file contents use browse."
      (raiseContextOrdered . Browse.recallPage)
  }
