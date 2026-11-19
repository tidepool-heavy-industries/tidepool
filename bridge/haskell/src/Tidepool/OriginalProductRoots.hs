-- Reconcile freshly prepared and transported native products for certification.
module Tidepool.OriginalProductRoots
  ( PriorHomeGroup, ReconciledOriginalProducts, reconcileOriginalProducts, unrecoveredExactProducts ) where

import Control.Monad (forM_, unless)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import Tidepool.ExactScope
  ( ExactScope, ExactProduct(..), ExactOriginalGroup(..), scopeAvailableOriginalProducts )

type PriorHomeGroup = (T.Text, T.Text, Maybe T.Text, Word)

newtype ReconciledOriginalProducts = ReconciledOriginalProducts [ExactProduct]

unrecoveredExactProducts :: ReconciledOriginalProducts -> [ExactProduct]
unrecoveredExactProducts (ReconciledOriginalProducts products) = products

reconcileOriginalProducts
  :: Maybe ExactScope -> [(String, String, [ExactOriginalGroup])]
  -> Either String ReconciledOriginalProducts
reconcileOriginalProducts scope recovered = do
  let owners = Map.fromList [((unit, name), groups) | (unit, name, groups) <- recovered]
  unless (Map.size owners == length recovered)
    (Left "duplicate recovered original owner in package root inventory")
  forM_ recovered $ \(_,_,groups) -> unless
    (Set.size (Set.fromList (map originalOrdinal groups)) == length groups)
    (Left "duplicate recovered original ordinal in package root inventory")
  let available = maybe [] scopeAvailableOriginalProducts scope
  forM_ available $ \original ->
    let owner = (originalUnit original,originalModule original)
    in forM_ (Map.lookup owner owners) $ \groups ->
      Left ("new original production replaces an admitted native carrier: " ++ show owner
        ++ "; native version=" ++ originalVersion original
        ++ "; admitted ordinals=" ++ show (map originalOrdinal (originalGroups original))
        ++ "; offered ordinals=" ++ show (map originalOrdinal groups))
  Right (ReconciledOriginalProducts available)
