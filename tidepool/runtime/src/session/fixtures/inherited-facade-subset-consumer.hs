{-# LANGUAGE DataKinds #-}
{-# LANGUAGE PackageImports #-}
{-# LANGUAGE TypeFamilies #-}
module InheritedFacadeConsumer where

import "freer-simple" Control.Monad.Freer (Eff)
import "tidepool-resume" Tidepool.Internal.Resume (Settled, settle)
import DECLARATION_FACADE_MODULE

data Fresh = Fresh
instance KeptClass Fresh where
  keptNumber _ = 40

__prepared :: Settled '[] Int
__prepared = settle (pure (if runHidden Fresh == 41 then keptNumber (Kept (41 :: KeptPayload Bool)) else error "incorrect hidden default") :: Eff '[] Int)
