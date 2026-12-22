{-# LANGUAGE ForeignFunctionInterface #-}

-- | Immutable custody of the encoded originals admitted by one physical request.
-- Readers live only during admission; consumers receive a sealed value and never
-- fall back to a producer path when a captured input is missing.
module Tidepool.RequestInputs
  ( RequestOriginalInputs, RequestInputReader, captureRequestInputs, RequestInputTokenReader, captureRequestInputTokens, withCapturedRequestInputTokens
  , CapturedOriginalContent, emptyCapturedOriginalContent, capturedOriginalContentBytes
  , OriginalInputReference(..), OwnedArenaRange, ownedArenaRange, continueRequestInputs, selectedOriginalContent
  , mergeCapturedOriginalContent, selectCapturedOriginalContent, capturedOriginalContentKeys
  , RetainedBodies, emptyRetainedBodies, retainedBodyBytes
  , retainInputBodies, releaseInputBodies, continueWithRetainedBodies, extendOriginalContent
  , requestCaptureByteLimit
  , capturedRequestInputToken
  , capturedRequestInput, mergeRequestInputs, aliasRequestInputs, requestInputRetained, retainRequestEncodedBytes, requestInputBytes, requestInputCount, requestInputBodies, transferRequestInputBodies, editDirectRequestInputBodies, revalidateRequestInputs, revalidateRequestInputsWith ) where

import Control.Exception (IOException, try, finally, bracket)
import Control.Monad (unless, when, forM_, foldM)
import qualified Data.ByteString as BS
import qualified Data.ByteString.Internal as BSI
import Data.Bits ((.&.))
import Foreign.C.Types (CInt(..))
import Foreign.Ptr (plusPtr)
import Control.Concurrent.MVar (newMVar, modifyMVar, modifyMVar_, readMVar)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import System.IO (SeekMode(AbsoluteSeek))
import System.Posix.IO (openFd, closeFd, OpenMode(ReadOnly), defaultFileFlags, OpenFileFlags(cloexec), fdSeek, fdReadBuf)
import System.Posix.Files (getFdStatus, fileSize)
import System.Posix.Types (Fd(..))
import System.FilePath (isAbsolute)
import System.Environment (lookupEnv)
import Text.Read (readMaybe)
import Tidepool.BoundedRead (readFileAtMost, FileObservations, FileObservation(..), observeFile, withFileObservations)
import Tidepool.ArtifactBytes
import Tidepool.Timing (readTimingEnabled, emitCount)

type RequestInputReader = FilePath -> Int -> IO BS.ByteString
type RequestInputTokenReader = FilePath -> Int -> IO ArtifactBytes

data RequestOriginalInputs = RequestOriginalInputs Integer Integer (Map.Map FilePath ArtifactBytes) (Map.Map String ArtifactBytes) (Map.Map FilePath FilePath)
  deriving Eq

instance Show RequestOriginalInputs where
  show (RequestOriginalInputs limit used inputs encoded aliases) = "RequestOriginalInputs "
    ++ show (limit,used,Map.size inputs,Map.size encoded,Map.size aliases)

requestInputBytes :: RequestOriginalInputs -> Integer
requestInputBytes (RequestOriginalInputs _ used _ _ _) = used

requestInputCount :: RequestOriginalInputs -> Int
requestInputCount (RequestOriginalInputs _ _ inputs _ _) = Map.size inputs

-- Path projection is invocation selection, not authority carried by a body.
requestInputBodies :: RequestOriginalInputs -> Map.Map FilePath ArtifactBytes
requestInputBodies (RequestOriginalInputs _ _ inputs _ aliases) =
  Map.union inputs (Map.mapMaybe (`Map.lookup` inputs) aliases)

transferRequestInputBodies :: [(FilePath,ArtifactBytes)] -> RequestOriginalInputs -> Either String RequestOriginalInputs
transferRequestInputBodies selected receiving =
  mergeRequestInputs receiving [RequestOriginalInputs 0 0 (Map.singleton path body) Map.empty Map.empty | (path,body) <- selected]

-- A logical world's keyed row owner maintains path reference counts. Its
-- custody contains direct bodies only, so retiring the last row reference can
-- release a path without scanning or retaining earlier transport envelopes.
-- Replacement is explicit; ordinary transfers continue to reject conflicts.
editDirectRequestInputBodies :: [(FilePath,Maybe ArtifactBytes)] -> RequestOriginalInputs
  -> Either String RequestOriginalInputs
editDirectRequestInputBodies changes original@(RequestOriginalInputs _ _ _ encoded aliases) = do
  unless (Map.null encoded && Map.null aliases)
    (Left "direct input edits require custody without encoded bodies or aliases")
  foldM edit original changes
  where
    edit (RequestOriginalInputs limit used files encoded' aliases') (path,replacement) = do
      unless (isAbsolute path) (Left "direct input edit path must be absolute")
      let previous = maybe 0 (toInteger . artifactLength) (Map.lookup path files)
          nextUsed = used - previous + maybe 0 (toInteger . artifactLength) replacement
      unless (nextUsed >= 0 && nextUsed <= limit)
        (Left "direct input edits exceed the receiving byte budget")
      let nextFiles = maybe (Map.delete path files) (\body -> Map.insert path body files) replacement
      pure (RequestOriginalInputs limit nextUsed nextFiles encoded' aliases')

-- Content has no path, request allowance or publication authority. A receiving
-- invocation selects its own paths and observations before it can consume it.
newtype CapturedOriginalContent = CapturedOriginalContent (Map.Map (String,Int) ArtifactBytes)

instance Show CapturedOriginalContent where
  show content = "CapturedOriginalContent " ++ show (capturedOriginalContentBytes content)

emptyCapturedOriginalContent :: CapturedOriginalContent
emptyCapturedOriginalContent = CapturedOriginalContent Map.empty

capturedOriginalContentBytes :: CapturedOriginalContent -> Integer
capturedOriginalContentBytes (CapturedOriginalContent content) =
  sum (map (toInteger . artifactLength) (Map.elems content))

capturedOriginalContentKeys :: CapturedOriginalContent -> Set.Set (String,Int)
capturedOriginalContentKeys (CapturedOriginalContent content) = Map.keysSet content

selectCapturedOriginalContent :: Set.Set (String,Int) -> CapturedOriginalContent -> CapturedOriginalContent
selectCapturedOriginalContent selected (CapturedOriginalContent content) =
  CapturedOriginalContent (Map.restrictKeys content selected)

mergeCapturedOriginalContent :: CapturedOriginalContent -> CapturedOriginalContent -> CapturedOriginalContent
mergeCapturedOriginalContent (CapturedOriginalContent selected) (CapturedOriginalContent previous) =
  CapturedOriginalContent (Map.union selected previous)

-- The resident index owns body bytes only. Each distinct retained
-- selection contributes its own path references, even when the bodies
-- coincide. References never authorize a receiving path or a compiler row.
data RetainedBodies = RetainedBodies !Integer !(Map.Map (String,Int) RetainedBody)
data RetainedBody = RetainedBody !Int !ArtifactBytes

emptyRetainedBodies :: RetainedBodies
emptyRetainedBodies = RetainedBodies 0 Map.empty

retainedBodyBytes :: RetainedBodies -> Integer
retainedBodyBytes (RetainedBodies bytes _) = bytes

retainInputBodies :: RequestOriginalInputs -> RetainedBodies -> RetainedBodies
retainInputBodies (RequestOriginalInputs _ _ files _ _) initial =
  Map.foldl' retain initial files
  where
    retain (RetainedBodies bytes known) body =
      let add Nothing = (toInteger (artifactLength body),Just (RetainedBody 1 body))
          add (Just (RetainedBody n prior)) = (0,Just (RetainedBody (n+1) prior))
          (extra,updated) = Map.alterF add (artifactContentKey body) known
      in RetainedBodies (bytes + extra) updated

releaseInputBodies :: RequestOriginalInputs -> RetainedBodies -> Maybe RetainedBodies
releaseInputBodies (RequestOriginalInputs _ _ files _ _) initial =
  Map.foldl' release (Just initial) files
  where
    release current body = do
      RetainedBodies bytes known <- current
      let remove Nothing = (Nothing,Nothing)
          remove (Just (RetainedBody 1 _)) = (Just (toInteger (artifactLength body)),Nothing)
          remove (Just (RetainedBody n prior)) = (Just 0,Just (RetainedBody (n-1) prior))
          (freed,updated) = Map.alterF remove (artifactContentKey body) known
      amount <- freed
      pure $! RetainedBodies (bytes - amount) updated

-- Every accepted image remains eligible for decoding. Only bodies absent
-- from both the World index and earlier images need another storage charge.
extendOriginalContent :: RetainedBodies -> CapturedOriginalContent -> CapturedOriginalContent
  -> (CapturedOriginalContent,Integer)
extendOriginalContent (RetainedBodies _ bodies) (CapturedOriginalContent prior) (CapturedOriginalContent added) =
  let fresh = Map.difference added prior
      cost = Map.foldl' (\n body -> n + toInteger (artifactLength body)) 0 (Map.difference fresh bodies)
  in (CapturedOriginalContent (Map.union prior fresh),cost)

-- The range is a transport view, independent of logical path identity. Its
-- issuer retains the sealed backing arena through worker request completion.
data OwnedArenaRange = OwnedArenaRange !FilePath !Integer !Integer
  deriving (Eq, Show)

ownedArenaRange :: FilePath -> Integer -> Integer -> Either String OwnedArenaRange
ownedArenaRange endpoint extent offset
  | not (isAbsolute endpoint) = Left "owned arena endpoint is not absolute"
  | extent < 0 || offset < 0 || offset > extent = Left "invalid owned arena extent or offset"
  | otherwise = Right (OwnedArenaRange endpoint extent offset)

validateOwnedArenaRange :: OwnedArenaRange -> Int -> Either String ()
validateOwnedArenaRange (OwnedArenaRange _ extent offset) count
  | count < 0 || offset + toInteger count > extent = Left "owned input range leaves its arena"
  | otherwise = Right ()

-- Linux F_GET_SEALS and the required immutable memfd seals. The deployment
-- transport is Linux-specific; fresh file acquisition uses its ordinary reader.
foreign import ccall unsafe "fcntl" getArenaSeals :: CInt -> CInt -> IO CInt

readOwnedArenaRange :: OwnedArenaRange -> Int -> IO BS.ByteString
readOwnedArenaRange range@(OwnedArenaRange endpoint extent offset) count = do
  either fail pure (validateOwnedArenaRange range count)
  bracket (openFd endpoint ReadOnly defaultFileFlags {cloexec=True}) closeFd $ \fd@(Fd raw) -> do
    seals <- getArenaSeals raw 1034
    unless (seals >= 0 && seals .&. 15 == 15) (fail "owned arena lacks immutable seals")
    actualExtent <- toInteger . fileSize <$> getFdStatus fd
    unless (actualExtent == extent) (fail "owned arena extent differs from its descriptor")
    _ <- fdSeek fd AbsoluteSeek (fromInteger offset)
    bytes <- BSI.createAndTrim count $ \buffer ->
      let fill done
            | done == count = pure done
            | otherwise = do
                received <- fromIntegral <$> fdReadBuf fd (buffer `plusPtr` done) (fromIntegral (count - done))
                if received == 0 then pure done else fill (done + received)
      in fill 0
    unless (BS.length bytes == count) (fail "owned arena range is truncated")
    pure bytes

data OriginalInputReference = OriginalInputReference
  { originalInputPath :: FilePath
  , originalInputSha256 :: String
  , originalInputLength :: Int
  , originalInputOrigins :: [FilePath]
  , originalInputTransport :: OwnedArenaRange
  } deriving (Eq, Show)

requestCaptureByteLimit :: IO Integer
requestCaptureByteLimit = do
  configured <- lookupEnv "TIDEPOOL_REQUEST_CAPTURE_BYTES"
  case configured of
    Nothing -> pure (4 * 1024 * 1024 * 1024)
    Just value -> case readMaybe value of
      Just amount | amount > 0 -> pure amount
      _ -> fail "TIDEPOOL_REQUEST_CAPTURE_BYTES must be a positive integer"

-- Continuation imports selected content into a new allowance and observation
-- set. A missing worker copy is reconstructed only from the offered immutable
-- materialization; historical request paths never become fallback inputs.
continueRequestInputs :: CapturedOriginalContent -> [OriginalInputReference]
  -> IO RequestOriginalInputs
continueRequestInputs = continueWithRetainedBodies emptyRetainedBodies

continueWithRetainedBodies :: RetainedBodies -> CapturedOriginalContent
  -> [OriginalInputReference] -> IO RequestOriginalInputs
continueWithRetainedBodies (RetainedBodies _ shared) (CapturedOriginalContent content) references = do
  limit <- requestCaptureByteLimit
  timing <- readTimingEnabled
  fst <$> foldM (select timing) (RequestOriginalInputs limit 0 Map.empty Map.empty Map.empty,content) references
  where
    select timing (receiving@(RequestOriginalInputs limit used files encoded aliases),available) reference = do
      let path = originalInputPath reference
          sha = originalInputSha256 reference
          count = originalInputLength reference
      when (count < 0 || count == maxBound) (fail "invalid original input length")
      either fail pure (validateOwnedArenaRange (originalInputTransport reference) count)
      -- Reuse the indexed allocation even if another owner also supplied
      -- equal content. The receiving allowance still counts every path.
      let retainedBody = case Map.lookup (sha,count) shared of
            Just (RetainedBody _ body) -> Just body
            Nothing -> Map.lookup (sha,count) available
      (input,next) <- case retainedBody of
        Just retained -> do
          emitCount timing "original_inputs.content_hits" 1
          emitCount timing "original_inputs.content_hit_bytes" (toInteger count)
          pure (retained,available)
        Nothing -> do
          when (used + toInteger count > limit) (fail "continued original inputs exceed receiving byte budget")
          bytes <- readOwnedArenaRange (originalInputTransport reference) count
          let body = captureArtifactBytes bytes
          unless (artifactLength body == count && artifactSha256 body == sha)
            (fail "owned original materialization differs from its admitted bytes")
          emitCount timing "original_inputs.content_misses" 1
          emitCount timing "original_inputs.content_miss_bytes" (toInteger count)
          pure (body,Map.insert (sha,count) body available)
      selected <- case Map.lookup (Map.findWithDefault path path aliases) files of
        Just old | old == input -> pure receiving
        Just _ -> fail "continued original inputs conflict at one receiving path"
        Nothing -> do
          when (used + toInteger count > limit) (fail "continued original inputs exceed receiving byte budget")
          pure (RequestOriginalInputs limit (used + toInteger count)
            (Map.insert path input files) encoded aliases)
      withOrigins <- either fail pure (aliasRequestInputs
        [(origin,path,sha) | origin <- originalInputOrigins reference] selected)
      -- Equal image parts share one backing store even on a cold receiving
      -- request. Path obligations and the receiving charge remain independent.
      pure (withOrigins,next)

selectedOriginalContent :: [OriginalInputReference] -> RequestOriginalInputs
  -> Either String CapturedOriginalContent
selectedOriginalContent references (RequestOriginalInputs _ _ files _ aliases) =
  CapturedOriginalContent . Map.fromList <$> mapM select references
  where
    select reference = case Map.lookup
        (Map.findWithDefault (originalInputPath reference) (originalInputPath reference) aliases) files of
      Just input
        | artifactSha256 input == originalInputSha256 reference && artifactLength input == originalInputLength reference ->
          Right (artifactContentKey input,input)
      _ -> Left "selected original content lacks its exact receiving capture"

-- Each extension shares the preceding immutable map. The budget charges every
-- retained encoded byte, including graphs, Core and home package sidecars;
-- GHC's separately retained decoded structures are not charged as encoded bytes.
captureRequestInputs :: Maybe RequestOriginalInputs -> (RequestInputReader -> IO a)
  -> IO (a, RequestOriginalInputs)
captureRequestInputs previous action = captureRequestInputTokens previous $ \readToken ->
  action (\path bound -> artifactBytes <$> readToken path bound)

captureRequestInputTokens :: Maybe RequestOriginalInputs -> (RequestInputTokenReader -> IO a)
  -> IO (a, RequestOriginalInputs)
captureRequestInputTokens = withRequestInputTokens CaptureMissingFiles

-- Continued originals supply every selected part. A receiving alias never
-- authorizes a filesystem read when its captured part is absent.
withCapturedRequestInputTokens :: RequestOriginalInputs -> (RequestInputTokenReader -> IO a)
  -> IO (a, RequestOriginalInputs)
withCapturedRequestInputTokens inputs = withRequestInputTokens CapturedPartsOnly (Just inputs)

data InputAcquisition = CaptureMissingFiles | CapturedPartsOnly

withRequestInputTokens :: InputAcquisition -> Maybe RequestOriginalInputs
  -> (RequestInputTokenReader -> IO a) -> IO (a, RequestOriginalInputs)
withRequestInputTokens acquisition previous action = do
  initial <- case previous of
    Just inputs -> pure inputs
    Nothing -> do
      limit <- requestCaptureByteLimit
      pure (RequestOriginalInputs limit 0 Map.empty Map.empty Map.empty)
  state <- newMVar (True,initial)
  let readInput path bound = modifyMVar state $ \(open,originals@(RequestOriginalInputs limit used inputs encoded aliases)) -> do
        unless open (fail "request admission reader used after sealing")
        when (bound < 0) (fail "negative request input bound")
        case Map.lookup (Map.findWithDefault path path aliases) inputs of
          Just input -> do
            when (artifactLength input > bound) (fail "captured request input exceeds its consumer byte bound")
            pure ((open,originals),input)
          Nothing -> do
            case acquisition of
              CapturedPartsOnly -> fail "continued original input is absent from its captured owner"
              CaptureMissingFiles -> pure ()
            let available = min (toInteger (min bound (maxBound - 1))) (limit - used)
            bytes <- readFileAtMost path (fromInteger available + 1)
            when (toInteger (BS.length bytes) > available)
              (fail "request original input capture exceeds its byte budget or artifact bound")
            timing <- readTimingEnabled
            emitCount timing "original_inputs.fresh_file_bytes" (toInteger (BS.length bytes))
            let captured = captureArtifactBytes bytes
                next = RequestOriginalInputs limit (used + toInteger (BS.length bytes))
                  (Map.insert path captured inputs) encoded aliases
            pure ((open,next),captured)
  result <- action readInput `finally` modifyMVar_ state (\(_,inputs) -> pure (False,inputs))
  (_,sealed) <- readMVar state
  pure (result,sealed)

capturedRequestInput :: RequestOriginalInputs -> FilePath -> String -> IO BS.ByteString
capturedRequestInput inputs path expected = artifactBytes <$> capturedRequestInputToken inputs path expected

capturedRequestInputToken :: RequestOriginalInputs -> FilePath -> String -> IO ArtifactBytes
capturedRequestInputToken (RequestOriginalInputs _ _ inputs _ aliases) path expected =
  case Map.lookup (Map.findWithDefault path path aliases) inputs of
    Just input | artifactSha256 input == expected -> pure input
    _ -> fail "request input is absent or differs from its admitted seal"

-- Transfer existing captures into the receiving request's budget. Equal paths
-- share their retained payload; conflicting captures cannot replace originals.
-- The receiver's allowance governs the union, regardless of donor allowances.
mergeRequestInputs :: RequestOriginalInputs -> [RequestOriginalInputs]
  -> Either String RequestOriginalInputs
mergeRequestInputs = foldM merge
  where
    merge receiving (RequestOriginalInputs _ _ files encoded aliases) = do
      withFiles <- foldM addFile receiving (Map.toAscList files)
      withEncoded <- foldM addEncoded withFiles (Map.toAscList encoded)
      aliasRequestInputs [(alias,path,artifactSha256 input) | (alias,path) <- Map.toAscList aliases
        , Just input <- [Map.lookup path files]] withEncoded
    addFile owner@(RequestOriginalInputs limit used files encoded aliases) (path,input) =
      case Map.lookup (Map.findWithDefault path path aliases) files of
        Just old | old == input -> Right owner
        Just _ -> Left "request capture transfer conflicts with an admitted path"
        Nothing | used + toInteger (artifactLength input) <= limit ->
          Right (RequestOriginalInputs limit (used + toInteger (artifactLength input))
            (Map.insert path input files) encoded aliases)
        _ -> Left "request capture transfer exceeds the receiving byte budget"
    addEncoded owner@(RequestOriginalInputs limit used files encoded aliases) (sha,input) =
      case Map.lookup sha encoded of
        Just old | old == input -> Right owner
        Just _ -> Left "request capture transfer conflicts with an encoded input"
        Nothing | used + toInteger (artifactLength input) <= limit ->
          Right (RequestOriginalInputs limit (used + toInteger (artifactLength input))
            files (Map.insert sha input encoded) aliases)
        _ -> Left "request capture transfer exceeds the receiving byte budget"

-- Durable copies of an admitted original share its payload and budget. Aliases
-- are explicit custody transfers; both source and copied paths remain terminal
-- observations, and neither is reopened by intermediate consumers.
aliasRequestInputs :: [(FilePath,FilePath,String)] -> RequestOriginalInputs
  -> Either String RequestOriginalInputs
aliasRequestInputs aliasesToAdd receiving = foldM addAlias receiving aliasesToAdd
  where
    addAlias owner@(RequestOriginalInputs limit used files encoded aliases) (alias,path,sha) = do
      let primary = Map.findWithDefault path path aliases
      input <- case Map.lookup primary files of
        Just value | artifactSha256 value == sha -> Right value
        _ -> Left "request alias lacks its admitted original seal"
      case Map.lookup (Map.findWithDefault alias alias aliases) files of
        Just old | old == input -> Right owner
        Just _ -> Left "request alias conflicts with an admitted path"
        Nothing -> Right (RequestOriginalInputs limit used files encoded (Map.insert alias primary aliases))

-- An encoded graph issued inside the request has no mutable producer path.
-- Its owning scope retains the bytes and facts together; charge those bytes in
-- the same request budget without introducing a path or a second file store.
retainRequestEncodedBytes :: [ArtifactBytes] -> RequestOriginalInputs -> Maybe RequestOriginalInputs
retainRequestEncodedBytes [] owner = Just owner
retainRequestEncodedBytes (body:rest) owner@(RequestOriginalInputs limit used files encoded aliases) =
  let sha = artifactSha256 body
  in case Map.lookup sha encoded of
    Just _ -> retainRequestEncodedBytes rest owner
    Nothing | used + toInteger (artifactLength body) <= limit ->
      retainRequestEncodedBytes rest (RequestOriginalInputs limit
        (used + toInteger (artifactLength body)) files
        (Map.insert sha body encoded) aliases)
    _ -> Nothing

requestInputRetained :: RequestOriginalInputs -> FilePath -> String -> Bool
requestInputRetained (RequestOriginalInputs _ _ inputs _ aliases) path expected =
  case Map.lookup (Map.findWithDefault path path aliases) inputs of
    Just input -> artifactSha256 input == expected
    Nothing -> False

-- Publication observes current producer paths independently of custody. A
-- transient mutation cannot change consumption, and persistent drift refuses
-- terminal publication. Async exceptions are not converted into validation.
revalidateRequestInputs :: RequestOriginalInputs -> IO (Either String ())
revalidateRequestInputs inputs = withFileObservations (\observations -> revalidateRequestInputsWith observations inputs)

revalidateRequestInputsWith :: FileObservations -> RequestOriginalInputs -> IO (Either String ())
revalidateRequestInputsWith observations (RequestOriginalInputs _ _ inputs _ aliases) = do
  let paths = Map.union inputs (Map.mapMaybe (`Map.lookup` inputs) aliases)
  result <- try $ forM_ (Map.toAscList paths) $ \(path,input) -> do
    current <- observeFile observations path (Just (artifactLength input))
    unless (observedByteCount current == artifactLength input && observedSha256 current == artifactSha256 input)
      (fail "request original input changed before publication")
  pure (either (Left . ("request original input changed before publication: " ++) . show) Right (result :: Either IOException ()))
