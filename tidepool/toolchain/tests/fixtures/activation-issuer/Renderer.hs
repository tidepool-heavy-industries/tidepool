{-# LANGUAGE DataKinds, FlexibleContexts, MagicHash, PackageImports #-}
module Input where

import Control.Monad.Freer (Eff)
import qualified Data.Text as TidepoolScaffoldText
import qualified GHC.Exts as TidepoolScaffoldExts
import qualified "tidepool-resume" Tidepool.Internal.Resume as TidepoolResume
import qualified Tidepool.Inspection as TidepoolInspection

__activationPreview :: TidepoolActivationInput -> Eff '[] (TidepoolScaffoldText.Text, Bool)
__activationPreview __activationInput = pure ({{ACTIVATION_PREVIEW}})
__tidepoolActivationConstraint :: TidepoolInspection.WorkbenchDisplay value => value -> ()
__tidepoolActivationConstraint _ = ()
__activationBudget :: Int
__activationBudget = 4096
__prepared input = TidepoolResume.settle (__activationPreview input)
__resume q x = TidepoolResume.settle (TidepoolResume.resumeLifted q x)
__applyEntry f n = TidepoolResume.settle (f (TidepoolScaffoldExts.I# n))
__applyValue f x = TidepoolResume.settle (f x)
