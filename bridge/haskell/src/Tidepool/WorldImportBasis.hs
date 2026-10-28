module Tidepool.WorldImportBasis
  ( SourcelessDemandScope(..), PhysicalSourceDemandScope(..)
  , PendingWorldPhysicalSource(..), WorldImportCandidate(..)
  , mergeWorldImportCandidates
  ) where

import Control.Monad (foldM, unless)
import qualified Data.Map.Strict as Map
import Tidepool.ExactHydration (ExactIfaceArtifact(..))
import Tidepool.ExactScope
  ( CanonicalInterfaceProof, VerifiedWorldDeclarationSurface
  , canonicalCertificateSha256, canonicalSourceSha256
  , verifiedWorldDeclarationInterface )

data SourcelessDemandScope
  = DirectLexicalImportRoot
  | RecipeOrLexicalClosureCandidate
  | PhysicalParentClosureCandidate
  deriving (Eq, Ord, Show)

data PhysicalSourceDemandScope
  = DirectHeaderSourceRoot
  | GraphDemandedSourceCandidate
  deriving (Eq, Ord, Show)

data PendingWorldPhysicalSource = PendingWorldPhysicalSource

data WorldImportCandidate source
  = AdmittedDeclarationFacade !VerifiedWorldDeclarationSurface
  | AdmittedSourcelessOriginal !SourcelessDemandScope !ExactIfaceArtifact
      !CanonicalInterfaceProof ![(String,String)]
  | PhysicalWorldImportCandidate !PhysicalSourceDemandScope !ExactIfaceArtifact
      !CanonicalInterfaceProof !source ![(String,String)]

-- Keep the first classification when later graph discovery reaches the same
-- owner. In particular, a source-less child cannot acquire physical authority
-- just because another root led to it. Conflicting exact owners refuse.
mergeWorldImportCandidates :: Map.Map (String,String) (WorldImportCandidate source)
  -> Map.Map (String,String) (WorldImportCandidate source)
  -> Either String (Map.Map (String,String) (WorldImportCandidate source))
mergeWorldImportCandidates held added = foldM insert held (Map.toAscList added)
  where
    insert held (key,candidate) = do
      unless (candidateKey candidate == key)
        (Left "World import candidate has a conflicting full owner")
      case Map.lookup key held of
        Nothing -> pure (Map.insert key candidate held)
        Just previous -> do
          unless (candidateIdentity previous == candidateIdentity candidate)
            (Left "World import discovery changed an admitted exact owner")
          pure held
    candidateKey candidate =
      let artifact = candidateArtifact candidate
      in (exactUnit artifact,exactModule artifact)
    candidateArtifact candidate = case candidate of
      AdmittedDeclarationFacade facade -> verifiedWorldDeclarationInterface facade
      AdmittedSourcelessOriginal _ artifact _ _ -> artifact
      PhysicalWorldImportCandidate _ artifact _ _ _ -> artifact
    candidateIdentity candidate = case candidate of
      AdmittedDeclarationFacade facade -> (verifiedWorldDeclarationInterface facade,Nothing,[])
      AdmittedSourcelessOriginal _ artifact proof edges ->
        (artifact,Just (canonicalCertificateSha256 proof,canonicalSourceSha256 proof),edges)
      PhysicalWorldImportCandidate _ artifact proof _ edges ->
        (artifact,Just (canonicalCertificateSha256 proof,canonicalSourceSha256 proof),edges)
