{-# LANGUAGE ExplicitNamespaces, TypeOperators #-}
{-# LANGUAGE DataKinds, FlexibleInstances, FlexibleContexts, GADTs #-}
{-# LANGUAGE MultiParamTypeClasses, NoImplicitPrelude, PackageImports, UndecidableInstances #-}

-- | The whole-cell root fixes the effect row. Dispatch participates in GHC's
-- constraint solving, but the typed segment lowers the original argument.
module Tidepool.Internal.CellExpression (__tidepoolCellExpression) where

import "base" Data.Type.Equality (type (~))
import "base" GHC.TypeError (ErrorMessage(Text), Unsatisfiable)
import "base" Prelude (IO, pure, (>>))
import "freer-simple" Control.Monad.Freer (Eff)

class TidepoolCellPure value
instance {-# OVERLAPPABLE #-} TidepoolCellPure value
instance {-# OVERLAPPING #-}
  Unsatisfiable ('Text "native IO actions cannot run in notebook cells; use display value for output or an available Tidepool effect")
  => TidepoolCellPure (IO value)
instance {-# OVERLAPPING #-}
  Unsatisfiable ('Text "an Eff action must use the current workbench effect row")
  => TidepoolCellPure (Eff effects value)

class TidepoolCellExpression row value where
  __tidepoolCellExpression :: value -> Eff row ()

instance {-# OVERLAPPING #-} (effects ~ row) => TidepoolCellExpression row (Eff effects value) where
  __tidepoolCellExpression action = action >> pure ()

instance {-# OVERLAPPABLE #-} TidepoolCellPure value => TidepoolCellExpression row value where
  __tidepoolCellExpression _ = pure ()
