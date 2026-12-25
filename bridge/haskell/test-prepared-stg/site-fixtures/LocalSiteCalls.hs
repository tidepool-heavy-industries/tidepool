{-# LANGUAGE RankNTypes #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeApplications #-}
module LocalSiteCalls where

import Tidepool.Actor (receive)

inferred :: Maybe Bool -> Maybe Bool -> (Maybe Bool, Maybe Bool)
inferred a b =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, one b)

concrete :: Maybe Bool -> Maybe Bool -> (Maybe Bool, Maybe Bool)
concrete a b =
  let {-# NOINLINE one #-}
      one Nothing = receive @Bool "fallback"
      one (Just value) = Just value
  in (one a, one b)

open :: forall a. Maybe a -> Maybe a -> (Maybe a, Maybe a)
open a b =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, one b)

-- A varying dictionary parameter precedes the shared result parameter.
varying :: Either Bool Bool -> Either Int Bool -> (Maybe Bool, Maybe Bool)
varying a b =
  let {-# NOINLINE one #-}
      one :: forall problem answer. Show problem => Either problem answer -> Maybe answer
      one (Left problem) = receive (show problem)
      one (Right value) = Just value
  in (one a, one b)

-- The enclosing argument keeps the helper under its lambda through tidy.
partial :: Maybe Bool -> (Maybe Bool, Maybe Bool -> Maybe Bool)
partial a =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, one)

-- The already concrete sites keep their original order around a local use.
closed :: Bool -> (Maybe Bool, Maybe Int)
closed value =
  let {-# NOINLINE one #-}
      one :: forall problem. Show problem => problem -> Maybe Bool
      one problem = receive @Bool (show problem)
  in (one value, receive @Int "second")

mixed :: Maybe Bool -> Maybe Int -> (Maybe Bool, Maybe Int)
mixed a b =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, one b)

partlyOpen :: Maybe Bool -> Maybe a -> (Maybe Bool, Maybe a)
partlyOpen a b =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, one b)

{-# NOINLINE consume #-}
consume :: (forall a. Maybe a -> Maybe a) -> Maybe Bool -> Maybe Bool
consume f = f

escape :: Maybe Bool -> Maybe Bool -> (Maybe Bool, Maybe Bool)
escape a b =
  let {-# NOINLINE one #-}
      one Nothing = receive "fallback"
      one (Just value) = Just value
  in (one a, consume one b)

-- The two uses of inner agree only after specializing outer.
nested :: Maybe Bool -> Maybe Bool
  -> ((Maybe Bool, Maybe Bool), (Maybe Bool, Maybe Bool))
nested a b =
  let {-# NOINLINE outer #-}
      outer x y =
        let {-# NOINLINE inner #-}
            inner Nothing = receive "fallback"
            inner (Just value) = Just value
        in (inner x, inner y)
  in (outer a b, outer b a)

{-# NOINLINE consumePartial #-}
consumePartial :: (forall extra. extra -> Maybe Bool) -> Bool -> (Maybe Bool, Maybe Bool)
consumePartial f b = (f b, f ())

-- The site parameter is known even though the second type argument is absent.
rankPartial :: Bool -> (Maybe Bool, Maybe Bool)
rankPartial b =
  let {-# NOINLINE one #-}
      one :: forall answer extra. extra -> Maybe answer
      one _ = receive @answer "fallback"
  in consumePartial (one @Bool) b
