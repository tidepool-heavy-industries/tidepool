module Tidepool.WorldImportBasis
  ( SourcelessDemandScope(..), PhysicalSourceDemandScope(..)
  , PendingWorldPhysicalSource(..), WorldImportCandidate(..)
  , WorldImportOwner, WorldImportPath(..), classifyWorldImportScopes
  , WorldImportReach, reachWorldImports, reachedOwners, coversTypeOwners
  , mergeWorldImportCandidates
  ) where

import Control.Monad (foldM, unless)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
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

promoteSourcelessScope :: SourcelessDemandScope -> SourcelessDemandScope -> SourcelessDemandScope
promoteSourcelessScope DirectLexicalImportRoot _ = DirectLexicalImportRoot
promoteSourcelessScope _ DirectLexicalImportRoot = DirectLexicalImportRoot
promoteSourcelessScope RecipeOrLexicalClosureCandidate _ = RecipeOrLexicalClosureCandidate
promoteSourcelessScope _ RecipeOrLexicalClosureCandidate = RecipeOrLexicalClosureCandidate
promoteSourcelessScope PhysicalParentClosureCandidate PhysicalParentClosureCandidate = PhysicalParentClosureCandidate

promotePhysicalScope :: PhysicalSourceDemandScope -> PhysicalSourceDemandScope -> PhysicalSourceDemandScope
promotePhysicalScope DirectHeaderSourceRoot _ = DirectHeaderSourceRoot
promotePhysicalScope _ DirectHeaderSourceRoot = DirectHeaderSourceRoot
promotePhysicalScope GraphDemandedSourceCandidate GraphDemandedSourceCandidate = GraphDemandedSourceCandidate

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

type WorldImportOwner = (String,String)

-- Physical paths retain their canonical edges, while declaration facades do
-- not expose implementation TYPE requirements as lexical edges.
data WorldImportPath
  = WorldImportFacade
  | WorldImportSourceless ![WorldImportOwner]
  | WorldImportPhysical ![WorldImportOwner]

-- Visit each (owner, reason) pair, so a later independent lexical route can
-- promote a previously physical-only child and its descendants. Root order
-- does not affect the resulting scope map.
classifyWorldImportScopes :: [(SourcelessDemandScope,WorldImportOwner)]
  -> Map.Map WorldImportOwner WorldImportPath
  -> Either String (Map.Map WorldImportOwner SourcelessDemandScope)
classifyWorldImportScopes roots paths = go Set.empty Map.empty roots
  where
    go _ scopes [] = Right scopes
    go seen scopes ((reason,owner):rest)
      | (owner,reason) `Set.member` seen = go seen scopes rest
      | otherwise = do
          path <- maybe (Left "World import provenance lost its selected owner") Right (Map.lookup owner paths)
          let next = Set.insert (owner,reason) seen
              children = case path of
                WorldImportFacade -> []
                WorldImportPhysical edges -> [(PhysicalParentClosureCandidate,child) | child <- edges]
                WorldImportSourceless edges ->
                  [(if reason == DirectLexicalImportRoot then RecipeOrLexicalClosureCandidate else reason,child)
                    | child <- edges]
              promoted = case path of
                WorldImportSourceless _ -> Map.insertWith promoteSourcelessScope owner reason scopes
                _ -> scopes
          go next promoted (children ++ rest)

-- Graph extension only adds seeds. Once all TYPE owners are reached,
-- further imports on the same inventory can neither add a candidate nor
-- encounter an unselected TYPE owner. A new inventory requires a fresh proof.
data WorldImportReach = WorldImportReach !(Set.Set WorldImportOwner) !Bool

reachedOwners :: WorldImportReach -> Set.Set WorldImportOwner
reachedOwners (WorldImportReach owners _) = owners

coversTypeOwners :: WorldImportReach -> Bool
coversTypeOwners (WorldImportReach _ complete) = complete

-- A physical-only child can be reached through its parent. Its direct
-- graph import cannot create the parent edge that would authorize it.
reachWorldImports :: Maybe (Set.Set WorldImportOwner) -> Set.Set WorldImportOwner
  -> Map.Map WorldImportOwner WorldImportPath
  -> Map.Map WorldImportOwner SourcelessDemandScope
  -> Map.Map WorldImportOwner PhysicalSourceDemandScope
  -> Either String WorldImportReach
reachWorldImports actual typeOwners paths sourcelessScopes physicalScopes = do
  let sourcelessOwners = Map.keysSet (Map.filter isSourceless paths)
      physicalOwners = Map.keysSet (Map.filter isPhysical paths)
  unless (Map.keysSet sourcelessScopes == sourcelessOwners
      && Map.keysSet physicalScopes == physicalOwners
      && Map.keysSet paths `Set.isSubsetOf` typeOwners)
    (Left "World import projection lost its admitted candidate scopes")
  reached <- visit Set.empty
    [owner | (owner,path) <- Map.toAscList paths, seed owner path]
  -- No graph root can collide with an empty TYPE roster. Keep the
  -- deferred summary walk out of that path.
  unless (Set.null typeOwners) $ mapM_ (\owner -> unless (owner `Set.notMember` typeOwners || owner `Set.member` reached)
    (Left ("unauthorized source-less home import: " ++ fst owner ++ ":" ++ snd owner)))
    (maybe [] Set.toAscList actual)
  -- Every reached key has a path and every path is a TYPE owner.
  pure (WorldImportReach reached (Set.size reached == Set.size typeOwners))
  where
    isSourceless (WorldImportSourceless _) = True
    isSourceless _ = False
    isPhysical (WorldImportPhysical _) = True
    isPhysical _ = False
    graphRoot owner = maybe False (Set.member owner) actual
    seed owner path = case path of
      WorldImportFacade -> True
      WorldImportSourceless _ -> case Map.lookup owner sourcelessScopes of
        Just DirectLexicalImportRoot -> True
        Just RecipeOrLexicalClosureCandidate -> graphRoot owner
        _ -> False
      WorldImportPhysical _ -> case Map.lookup owner physicalScopes of
        Just DirectHeaderSourceRoot -> True
        Just GraphDemandedSourceCandidate -> graphRoot owner
        _ -> False
    visit seen [] = Right seen
    visit seen (owner:rest)
      | owner `Set.member` seen = visit seen rest
      | otherwise = do
          path <- maybe (Left "World lexical import lacks its admitted candidate") Right (Map.lookup owner paths)
          let children = case path of
                WorldImportFacade -> []
                WorldImportSourceless edges -> edges
                WorldImportPhysical edges -> edges
          unless (all (`Map.member` paths) children)
            (Left "qualified source imports an unvalidated home owner")
          visit (Set.insert owner seen) (children ++ rest)

-- Retain established backing when later graph discovery reaches the same
-- owner, while joining independently admitted lexical reasons. A source-less
-- child cannot acquire physical backing from another traversal path.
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
          case (previous,candidate) of
            (AdmittedSourcelessOriginal oldScope artifact proof edges,
              AdmittedSourcelessOriginal newScope _ _ _) ->
                pure (Map.insert key (AdmittedSourcelessOriginal
                  (promoteSourcelessScope oldScope newScope) artifact proof edges) held)
            (PhysicalWorldImportCandidate oldScope artifact proof source edges,
              PhysicalWorldImportCandidate newScope _ _ _ _) ->
                pure (Map.insert key (PhysicalWorldImportCandidate
                  (promotePhysicalScope oldScope newScope) artifact proof source edges) held)
            _ -> pure held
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
