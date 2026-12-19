use crate::model::{Date, Edge, Relations, Show, Tag, Title};
use serde::de::{self, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::marker::PhantomData;

// A derived struct can also deserialize a positional array. AniList and
// persisted records require objects, including for all nested records.
#[derive(Default)]
pub(super) struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapOnly<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapOnly<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(MapOnly(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
struct Required<T>(Option<T>);

impl<T: Default> Default for Required<T> {
    fn default() -> Self {
        Self(Some(T::default()))
    }
}

impl<T: Default> Required<T> {
    fn value<E: de::Error, const UPSTREAM: bool>(self) -> Result<T, E> {
        match self.0 {
            Some(value) => Ok(value),
            // The wire may contain null for fields such as season and format.
            // Keep Go's wire defaults without accepting nulls in stored data.
            None if UPSTREAM => Ok(T::default()),
            None => Err(E::custom("null required field")),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ShowFields {
    id: Required<i64>,
    id_mal: Option<i64>,
    title: Required<Object<Title>>,
    format: Required<String>,
    duration: Option<i64>,
    tags: Option<Vec<Object<TagFields>>>,
    season: Required<String>,
    start_date: Required<Object<Date>>,
    relations: Option<Object<RelationFields>>,
    country_of_origin: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TagFields {
    name: Required<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RelationFields {
    edges: Option<Vec<Object<EdgeFields>>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EdgeFields {
    relation_type: Required<String>,
}

pub(super) struct Record<const UPSTREAM: bool>(pub Show);

impl<'de, const UPSTREAM: bool> Deserialize<'de> for Record<UPSTREAM> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Object(fields) = Object::<ShowFields>::deserialize(deserializer)?;
        let relations = match fields.relations {
            Some(Object(relations)) => Some(Relations {
                edges: relations
                    .edges
                    .unwrap_or_default()
                    .into_iter()
                    .map(|Object(edge)| {
                        Ok(Edge {
                            relation_type: edge.relation_type.value::<_, UPSTREAM>()?,
                        })
                    })
                    .collect::<Result<_, D::Error>>()?,
            }),
            None => None,
        };
        Ok(Self(Show {
            id: fields.id.value::<_, UPSTREAM>()?,
            id_mal: fields.id_mal,
            title: fields.title.value::<_, UPSTREAM>()?.0,
            format: fields.format.value::<_, UPSTREAM>()?,
            duration: fields.duration,
            tags: fields
                .tags
                .unwrap_or_default()
                .into_iter()
                .map(|Object(tag)| {
                    Ok(Tag {
                        name: tag.name.value::<_, UPSTREAM>()?,
                    })
                })
                .collect::<Result<_, D::Error>>()?,
            season: fields.season.value::<_, UPSTREAM>()?,
            start_date: fields.start_date.value::<_, UPSTREAM>()?.0,
            relations,
            country_of_origin: if UPSTREAM {
                Some(fields.country_of_origin.unwrap_or_default())
            } else {
                fields.country_of_origin
            },
        }))
    }
}
