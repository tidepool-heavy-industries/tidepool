-- Reconcile freshly prepared and transported native products for certification.
module Tidepool.OriginalProductRoots
  ( PriorHomeGroup, ReconciledOriginalProducts, reconcileOriginalProducts
  , unrecoveredExactProducts, extendReconciledCoverage ) where

import Control.Monad (forM, forM_, unless, void)
import qualified Data.Map.Merge.Strict as Merge
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import Tidepool.ExactScope
  ( ExactScope, ExactProduct(..), scopeAvailableNativeInputs
  , NativeCoverage(CompleteNative), nativeFragments, extendNativeCoverage )
import Tidepool.ExecutionEncode
  ( ModuleProductEncoding, ModuleProductGroups(..), moduleProductGroups, moduleProductInput )
import Tidepool.ExecutionSchema (ProjectedGroup(..))

type PriorHomeGroup = (T.Text, T.Text, Maybe T.Text, Word)
type NativeRoster = Map.Map (T.Text,T.Text) NativeCoverage

data ReconciledOriginalProducts = ReconciledOriginalProducts [ExactProduct] !NativeRoster

unrecoveredExactProducts :: ReconciledOriginalProducts -> [ExactProduct]
unrecoveredExactProducts (ReconciledOriginalProducts products _) = products

-- Coverage comes from the encoder's issuance, never from how many groups
-- happened to be reached. The same checked roster feeds stage admission.
reconcileOriginalProducts :: Maybe ExactScope -> [ModuleProductEncoding]
  -> Either String ReconciledOriginalProducts
reconcileOriginalProducts scope recovered = do
  owners <- fmap Map.fromList $ forM recovered $ \encoded -> do
    let (unit,name,_,groups) = moduleProductInput encoded
    issued <- case moduleProductGroups encoded of
      CompleteModuleGroups{} -> do
        unless (Set.size (Set.fromList (map projectedOriginalOrdinal groups)) == length groups)
          (Left "duplicate recovered original ordinal in package root inventory")
        pure CompleteNative
      SelectedModuleGroups{} -> nativeFragments
        [(projectedOriginalOrdinal group,projectedBinders group) | group <- groups]
    pure ((unit,name),issued)
  unless (Map.size owners == length recovered)
    (Left "duplicate recovered original owner in package root inventory")
  let available = maybe [] scopeAvailableNativeInputs scope
  forM_ available $ \(original,coverage) -> do
    let owner = (T.pack (originalUnit original),T.pack (originalModule original))
    forM_ (Map.lookup owner owners) (void . extendNativeCoverage coverage)
  pure (ReconciledOriginalProducts (map fst available) owners)

-- Only newly emitted groups extend the predecessor. A supplied exact
-- carrier remains an independent input and confers no new authority.
extendReconciledCoverage :: NativeRoster -> ReconciledOriginalProducts -> Either String NativeRoster
extendReconciledCoverage previous (ReconciledOriginalProducts _ issued) =
  Merge.mergeA Merge.preserveMissing Merge.preserveMissing
    (Merge.zipWithAMatched (const extendNativeCoverage)) previous issued
