-- Reconcile freshly prepared and transported native products for certification.
module Tidepool.OriginalProductRoots
  ( PriorHomeGroup, OriginalProduction(..), ReconciledOriginalProducts, reconcileOriginalProducts, unrecoveredExactProducts ) where

import Control.Monad (forM_, unless)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import Tidepool.ExactScope
  ( ExactScope, ExactProduct(..), ExactOriginalGroup(..), scopeAvailableNativeInputs
  , nativeFragments, extendNativeCoverage )

type PriorHomeGroup = (T.Text, T.Text, Maybe T.Text, Word)

data OriginalProduction
  = CompleteProduction [ExactOriginalGroup]
  | FragmentProduction [ExactOriginalGroup]

newtype ReconciledOriginalProducts = ReconciledOriginalProducts [ExactProduct]

unrecoveredExactProducts :: ReconciledOriginalProducts -> [ExactProduct]
unrecoveredExactProducts (ReconciledOriginalProducts products) = products

reconcileOriginalProducts
  :: Maybe ExactScope -> [(String, String, OriginalProduction)]
  -> Either String ReconciledOriginalProducts
reconcileOriginalProducts scope recovered = do
  let owners = Map.fromList [((unit, name), groups) | (unit, name, groups) <- recovered]
  unless (Map.size owners == length recovered)
    (Left "duplicate recovered original owner in package root inventory")
  forM_ recovered $ \(_,_,production) -> do
    let groups = case production of
          CompleteProduction rows -> rows
          FragmentProduction rows -> rows
    unless (Set.size (Set.fromList (map originalOrdinal groups)) == length groups)
      (Left "duplicate recovered original ordinal in package root inventory")
  let available = maybe [] scopeAvailableNativeInputs scope
  forM_ available $ \(original,coverage) -> do
    let owner = (originalUnit original,originalModule original)
    forM_ (Map.lookup owner owners) $ \production -> case production of
      CompleteProduction _ -> Left ("new production replaces an admitted native carrier: " ++ show owner)
      FragmentProduction rows -> do
        extension <- nativeFragments [(fromIntegral (originalOrdinal group),originalBinders group) | group <- rows]
        _ <- extendNativeCoverage coverage extension
        pure ()
  Right (ReconciledOriginalProducts (map fst available))
