{-# LANGUAGE GHC2024 #-}
module SegmentProbeSupport
  ( segmentRecord
  , segmentRecordRendered
  , carrierBaseline
  , lateCarrierIncrement
  , lateCarrierDouble
  , lateCarrierNegate
  , lateCarrierTextLength
  ) where

import Prelude (Int)
import qualified Prelude as P
import qualified Data.Text as T
import Control.Monad.Freer (Eff, Member, send)
import Tidepool.Effects (Console(..))

segmentRecord :: Member Console effects => Int -> Eff effects ()
segmentRecord value = send (Print (T.pack (P.show value)))

segmentRecordRendered :: Member Console effects => T.Text -> Eff effects ()
segmentRecordRendered value = send (Print value)

-- Keep reuse-test demand as original call edges rather than inlining or
-- specialization. The uncalled negate helper distinguishes partial selection.
{-# OPAQUE carrierBaseline #-}
carrierBaseline :: Int -> Int
carrierBaseline value = value

{-# OPAQUE lateCarrierIncrement #-}
lateCarrierIncrement :: Int -> Int
lateCarrierIncrement value = value P.+ 1

{-# OPAQUE lateCarrierDouble #-}
lateCarrierDouble :: Int -> Int
lateCarrierDouble value = addPair value (P.fst carrierSeeds)

-- Swapping these same-typed lazy fields would change the recorded answer.
{-# OPAQUE carrierSeeds #-}
carrierSeeds :: (Int, Int)
carrierSeeds = (lateCarrierTextLength "tag", lateCarrierTextLength "unused")

-- Only the private recursive group requests the exported increment.
{-# OPAQUE addPair #-}
addPair :: Int -> Int -> Int
addPair n acc
  | n P.<= 0 = acc P.+ (2 P.* n)
  | P.otherwise = addSecond (n P.- 1) (lateCarrierIncrement acc)

{-# OPAQUE addSecond #-}
addSecond :: Int -> Int -> Int
addSecond n acc = addPair n (lateCarrierIncrement acc)

{-# OPAQUE lateCarrierNegate #-}
lateCarrierNegate :: Int -> Int
lateCarrierNegate value = P.negate value

{-# OPAQUE lateCarrierTextLength #-}
lateCarrierTextLength :: P.String -> Int
lateCarrierTextLength value = T.length (T.pack value)
